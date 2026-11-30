use super::super::RollbackWork;
use super::{
    AmericanExerciseMarket, AmericanOption, FiniteDifferenceScheme, FiniteDifferenceVanillaEngine,
    Payoff, PricingContext, Result, SpatialGrid, VanillaOptionChanges, american, deterministic,
    diffusion, invalid_grid, local_volatility, payoff, strike_group_len,
    surface::{strike_rollback_work, validate_expiry_work},
};

impl FiniteDifferenceVanillaEngine {
    pub(in crate::engines::finite_difference) fn price_american_surface(
        &self,
        template: &AmericanOption,
        context: &PricingContext,
        expiries: &[crate::Timestamp],
        strikes: &[f64],
    ) -> Result<Vec<Vec<f64>>> {
        local_volatility::validate_model(context)?;
        let valuation = context.valuation_time();
        super::super::validate_finite_difference_surface_size(expiries.len(), strikes.len())?;
        for &strike in strikes {
            crate::cancellation::check()?;
            crate::error::finite(strike, true, "strike")?;
        }
        for &expiry in expiries {
            crate::cancellation::check()?;
            if expiry < valuation || valuation < template.effective_time() {
                return Err(invalid_grid(
                    "American surface requires valuation within contract life",
                ));
            }
        }
        if expiries.is_empty() {
            return Ok(Vec::new());
        }
        let mut ordered = expiries.to_vec();
        ordered.sort_unstable();
        ordered.dedup();
        let end = ordered[ordered.len() - 1];
        context.validate_curve_coverage(end)?;
        if strikes.is_empty() {
            return Ok(vec![Vec::new(); expiries.len()]);
        }
        let contract = |expiry| {
            template.replace(VanillaOptionChanges {
                expiry_time: Some(expiry),
                ..Default::default()
            })
        };
        let mut unique = strikes.to_vec();
        unique.sort_unstable_by(f64::total_cmp);
        unique.dedup_by(|a, b| a.to_bits() == b.to_bits());
        let columns = strikes
            .iter()
            .map(|strike| {
                crate::cancellation::check()?;
                unique
                    .binary_search_by(|candidate| candidate.total_cmp(strike))
                    .map_err(|_| super::super::unstable())
            })
            .collect::<Result<Vec<_>>>()?;
        let budget = RollbackWork::default();
        let local = local_volatility::local_model(context);
        let settings = self.settings;
        let scalar = |dates: &[crate::Timestamp], strikes: &[f64]| {
            if strikes.len() == 1
                || deterministic::enabled(context)
                || settings.asset_step_count < 128
                || settings.scheme != FiniteDifferenceScheme::Rannacher
                || local.is_none() && settings.asset_upper_boundary.is_some()
            {
                validate_expiry_work(dates, strikes.len() as u64, |expiry| {
                    if valuation < expiry && deterministic::enabled_until(context, expiry)? {
                        Ok(AmericanExerciseMarket::estimate_intervals(context, expiry))
                    } else {
                        strike_rollback_work(context, settings, expiry)
                    }
                })?;
            }
            dates
                .iter()
                .map(|&expiry| {
                    crate::cancellation::check()?;
                    self.price_american_strikes_with_budget(
                        &contract(expiry)?,
                        context,
                        strikes,
                        &budget,
                    )
                })
                .collect::<Result<Vec<_>>>()
        };
        let shared = |sigma: f64, strikes: &[f64]| -> Result<Option<_>> {
            let spot = context.spot_price();
            // A singleton can roll back its own payoff on the original spot grid.
            let reference = if let [strike] = strikes {
                *strike
            } else {
                spot
            };
            let mut low = f64::INFINITY;
            let mut high = 0.0_f64;
            let queries = strikes
                .iter()
                .map(|&strike| {
                    crate::cancellation::check()?;
                    let normalized = spot * (reference / strike);
                    let scale = strike / reference;
                    if !normalized.is_normal() || !scale.is_normal() {
                        return Err(super::super::unstable());
                    }
                    low = low.min(normalized);
                    high = high.max(normalized);
                    Ok((normalized, scale))
                })
                .collect::<Result<Vec<_>>>()?;
            if low.min(spot) < 0.5 * high.max(spot) {
                return Ok(None);
            }
            let longest = valuation.years_until(end);
            let first = ordered.partition_point(|&date| {
                let tenor = valuation.years_until(date);
                tenor < 0.25 * longest || sigma * tenor.sqrt() < 0.04
            });
            let (short, live) = ordered.split_at(first);
            if live.len() < 2 {
                return Ok(None);
            }
            let mut surface = AmericanSurface {
                times: live.iter().map(|&expiry| expiry.years_until(end)).collect(),
                queries,
                rows: Vec::with_capacity(live.len()),
                budget: &budget,
            };
            if surface.times.windows(2).any(|pair| pair[0] <= pair[1])
                || surface.times[0] >= longest
            {
                return Ok(None);
            }
            let anchor = super::super::solution::at_spot(context, high)?;
            let payoff = Payoff::vanilla(template.option_type(), reference, true);
            super::super::solve_model(
                end,
                payoff,
                &anchor,
                self.settings,
                true,
                low,
                sigma,
                None,
                Some(&mut surface),
            )?;
            if surface.rows.len() != live.len() {
                return Err(super::super::unstable());
            }
            Ok(Some((short, surface.rows)))
        };
        let model = context.bsm_parameters().ok().filter(|model| {
            settings.asset_upper_boundary.is_none()
                && settings.scheme == FiniteDifferenceScheme::Rannacher
                && settings.asset_step_count >= 128
                && !diffusion::uses_business_time(context)
                && model.risk_free_curve().exact_flat_rate().is_some()
                && model.dividend_curve().exact_flat_rate().is_some()
        });
        let rows = if let Some(model) = model {
            let mut rows: Vec<_> = ordered
                .iter()
                .map(|_| Vec::with_capacity(unique.len()))
                .collect();
            let mut remaining = unique.as_slice();
            while !remaining.is_empty() {
                crate::cancellation::check()?;
                let (group, tail) =
                    remaining.split_at(strike_group_len(context.spot_price(), remaining, |&k| k));
                let prices = match shared(model.volatility(), group) {
                    Ok(Some((short, long_rows))) => {
                        let mut prices = scalar(short, group)?;
                        prices.extend(long_rows);
                        prices
                    }
                    Err(error @ crate::Error::Io(_)) => return Err(error),
                    Ok(None) | Err(_) => scalar(&ordered, group)?,
                };
                for (row, prices) in rows.iter_mut().zip(prices) {
                    row.extend(prices);
                }
                remaining = tail;
            }
            rows
        } else if let Some(local) = local {
            american::local_surface(
                self,
                template,
                context,
                (local, &ordered, &unique),
                scalar,
                &budget,
            )?
        } else {
            scalar(&ordered, &unique)?
        };
        expiries
            .iter()
            .map(|expiry| {
                crate::cancellation::check()?;
                let index = ordered
                    .binary_search(expiry)
                    .map_err(|_| super::super::unstable())?;
                columns
                    .iter()
                    .map(|&column| {
                        crate::cancellation::check()?;
                        Ok(rows[index][column])
                    })
                    .collect()
            })
            .collect()
    }
}

pub(in crate::engines::finite_difference) struct AmericanSurface<'a> {
    times: Vec<f64>,
    queries: Vec<(f64, f64)>,
    rows: Vec<Vec<f64>>,
    budget: &'a RollbackWork,
}

impl AmericanSurface<'_> {
    pub(in crate::engines::finite_difference) fn charge(
        &self,
        assets: u64,
        steps: u64,
    ) -> Result<()> {
        self.budget
            .charge(assets.saturating_mul(steps).saturating_add(
                (assets + self.queries.len() as u64).saturating_mul(self.times.len() as u64),
            ))
    }

    pub(in crate::engines::finite_difference) fn times(&self) -> &[f64] {
        &self.times
    }

    pub(in crate::engines::finite_difference) fn capture(
        &mut self,
        time: f64,
        space: &SpatialGrid,
        values: &[f64],
        payoff: Payoff,
    ) -> Result<()> {
        if self
            .times
            .get(self.rows.len())
            .is_some_and(|next| next.to_bits() == time.to_bits())
        {
            let spline = space.spline(values.to_vec());
            let row = self
                .queries
                .iter()
                .map(|&(spot, scale)| {
                    crate::cancellation::check()?;
                    let [mut price, ..] = space.sample(&spline, spot);
                    if space.exercise_cell(&spline, spot, |asset| payoff.value(asset)) {
                        price = payoff.value(spot);
                    }
                    let price = payoff::checked_price(payoff, spot, price, [0.0; 2], 0.0)?;
                    crate::numerics::checked(price * scale)
                })
                .collect::<Result<_>>()?;
            self.rows.push(row);
        }
        Ok(())
    }
}
