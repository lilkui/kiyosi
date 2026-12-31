use super::{
    AutocallableBarrierState, AutocallableNote, AutocallableTerms, PricingContext, Result,
};
use crate::Timestamp;
use crate::instruments::autocallable::ObservationEvent;

pub(crate) struct Initial {
    pub knocked_in: bool,
    pub settlement: Option<f64>,
    pub coupon: f64,
}
pub(crate) fn initial<T: AutocallableTerms>(
    note: &AutocallableNote<T>,
    context: &PricingContext,
) -> Initial {
    if note.barrier_state() == Some(AutocallableBarrierState::KnockedOut) {
        return Initial {
            knocked_in: false,
            settlement: Some(0.0),
            coupon: 0.0,
        };
    }
    let mut knocked_in = note.barrier_state() == Some(AutocallableBarrierState::KnockedIn);
    if note.daily_at(context) {
        knocked_in |= note.view().below_knock_in(context.spot_price());
    }
    let current = note.event_at(context.valuation_time());
    let coupon = current.map_or(0.0, |r| {
        note.observation_coupon(r, |level| context.spot_price() >= level)
    });
    let settlement = if context.valuation_time() == note.expiry_time() {
        Some(expiry_payment(
            note,
            context.spot_price(),
            knocked_in,
            current,
        ))
    } else {
        current
            .filter(|r| r.has_knock_out() && context.spot_price() >= r.knock_out_level())
            .map(|record| note.knock_out_payment(record) + coupon)
    };
    Initial {
        knocked_in,
        settlement,
        coupon,
    }
}

pub(crate) fn expiry_payment<T: AutocallableTerms>(
    note: &AutocallableNote<T>,
    spot: f64,
    knocked_in: bool,
    record: Option<&ObservationEvent>,
) -> f64 {
    settlement_with_coupon(note, spot, record, || {
        knocked_in || note.observes_knock_in(note.expiry_time()) && note.view().below_knock_in(spot)
    })
}

fn settlement_with_coupon<T: AutocallableTerms>(
    note: &AutocallableNote<T>,
    spot: f64,
    record: Option<&ObservationEvent>,
    knocked_in: impl FnOnce() -> bool,
) -> f64 {
    let coupon = record.map_or(0.0, |r| note.observation_coupon(r, |level| spot >= level));
    coupon
        + if let Some(r) = record.filter(|r| r.has_knock_out() && spot >= r.knock_out_level()) {
            note.knock_out_payment(r)
        } else {
            note.terminal(spot, knocked_in())
        }
}

pub(crate) fn future_event_times<T: AutocallableTerms>(
    note: &AutocallableNote<T>,
    context: &PricingContext,
    daily: bool,
) -> Result<Vec<Timestamp>> {
    event_times_through(note, context, daily, note.expiry_time())
}

pub(crate) fn event_times_through<T: AutocallableTerms>(
    note: &AutocallableNote<T>,
    context: &PricingContext,
    daily: bool,
    horizon: Timestamp,
) -> Result<Vec<Timestamp>> {
    crate::cancellation::check()?;
    let events = note.events();
    let first = events.partition_point(|record| record.time <= context.valuation_time());
    let count = events[first..].partition_point(|record| record.time <= horizon);
    let mut times = Vec::with_capacity(count + 1);
    for chunk in events[first..first + count].chunks(1024) {
        crate::cancellation::check()?;
        times.extend(chunk.iter().map(|r| r.time));
    }
    if let Some(clock) = note.observation_clock_time().filter(|_| daily) {
        times.extend(crate::ObservationSchedule::daily_times(
            context.valuation_time(),
            horizon,
            note.calendar(),
            false,
            clock,
        )?);
    }
    times.push(horizon);
    times.sort_unstable();
    times.dedup();
    Ok(times)
}

pub(crate) fn validate<T: AutocallableTerms>(
    note: &AutocallableNote<T>,
    context: &PricingContext,
) -> Result<()> {
    validate_with_work_check(note, context, |_| Ok(()))
}

pub(crate) fn validate_with_work_check<T: AutocallableTerms>(
    note: &AutocallableNote<T>,
    context: &PricingContext,
    charge: impl Fn(u64) -> Result<()>,
) -> Result<()> {
    crate::instruments::monitoring::validate_life(note, context)?;
    note.prior_with_work_check(context.valuation_time(), charge)?;
    Ok(())
}

pub(crate) fn fixed_value<T: AutocallableTerms>(
    note: &AutocallableNote<T>,
    context: &PricingContext,
    knocked_in: bool,
) -> Option<f64> {
    fixed_value_at(note, context, context.valuation_time(), knocked_in)
}

#[expect(
    clippy::float_cmp,
    reason = "Only identical terminal payments are fixed."
)]
pub(super) fn fixed_expiry_payment<T: AutocallableTerms>(
    note: &AutocallableNote<T>,
    first_observation: Timestamp,
    knocked_in: bool,
) -> Option<f64> {
    let t = note.view();
    let earlier_knock_in = t.daily_knock_in()
        && first_observation < note.expiry_time()
        && note
            .has_daily_observation(first_observation, note.expiry_time().add_micros(-1).ok()?)
            .ok()?;
    let expiry = note.expiry_time();
    let event = note.event_at(expiry);
    let out = event
        .filter(|r| r.has_knock_out())
        .map(ObservationEvent::knock_out_level);
    let hit = t
        .knock_in
        .filter(|_| note.knock_in_affects_payoff() && note.observes_knock_in(expiry))
        .map(|ki| ki.level);
    // A previous hit leaves the whole downside active until knock-out.
    let limit = if knocked_in || earlier_knock_in {
        f64::INFINITY
    } else {
        hit.unwrap_or(0.0)
    };
    if t.downside().is_some_and(|d| {
        d.lower_strike < d.upper_strike.min(limit).min(out.unwrap_or(f64::INFINITY))
    }) {
        return None;
    }
    // With no sloping region, the combined payment can change only at these barriers.
    let payment = |spot, prior| {
        settlement_with_coupon(note, spot, event, || {
            prior || hit.is_some_and(|level| spot < level)
        })
    };
    let redemption = payment(0.0, knocked_in);
    let coupon = event.and_then(ObservationEvent::coupon_barrier_level);
    for spot in [Some(0.0), hit, out, coupon].into_iter().flatten() {
        if payment(spot, knocked_in) != redemption
            || earlier_knock_in && payment(spot, true) != redemption
        {
            return None;
        }
    }
    Some(redemption)
}

#[expect(
    clippy::float_cmp,
    reason = "Exact payoff terms and exactly recoverable discounted payments determine whether valuation is constant."
)]
pub(crate) fn fixed_value_at<T: AutocallableTerms>(
    note: &AutocallableNote<T>,
    context: &PricingContext,
    time: Timestamp,
    knocked_in: bool,
) -> Option<f64> {
    let expiry = note.expiry_time();
    // The valuation-time fixing is already reflected in knocked_in.
    let first_observation = if time < expiry {
        time.add_micros(1).ok()?
    } else {
        expiry
    };
    let redemption = fixed_expiry_payment(note, first_observation, knocked_in)?;
    let discount = |date: Timestamp| {
        context
            .model_parameters()
            .risk_free_curve()
            .factor(time, date)
            .ok()
    };
    let factor = discount(expiry)?;
    let value = redemption * factor;
    if !factor.is_normal() || !value.is_finite() {
        return None;
    }
    let mut coupons = 0.0;
    for record in note.events().iter().rev().take_while(|r| r.time > time) {
        if record.time == expiry {
            continue;
        }
        crate::cancellation::check().ok()?;
        let discount = discount(record.time)?;
        if !discount.is_normal() {
            return None;
        }
        // A coupon triggered exactly on knock-out belongs only to the redemption leg.
        let conditional = note.observation_coupon(record, |level| level > 0.0);
        if conditional != 0.0
            && (!record.has_knock_out()
                || record.coupon_barrier_level() != Some(record.knock_out_level()))
        {
            return None;
        }
        if record.has_knock_out()
            && (note.knock_out_payment(record) + conditional) * discount != value + coupons
        {
            return None;
        }
        if record.coupon_barrier_level() == Some(0.0) {
            coupons += note.period_coupon() * discount;
            if !coupons.is_finite() {
                return None;
            }
        }
    }
    Some(value + coupons)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        BlackScholesMertonParameters, Date, KnockInObservation, SnowballObservation,
        SnowballOption, SnowballTerms, TimeOfDay, TradingCalendar,
    };

    #[test]
    fn future_events_merge_exact_daily_autocall_and_expiry_times() -> Result<()> {
        let clock = TimeOfDay::new(15, 0, 0, 123_456)?;
        let now = Date::new(2025, 1, 3)?.at_time(clock);
        let sunday = now.add_days(2)?;
        let monday = now.add_days(3)?;
        let tuesday = now.add_days(4)?;
        let expiry = tuesday.add_micros(1)?;
        let calendar = TradingCalendar::custom(
            TradingCalendar::weekdays(),
            vec![monday.date()],
            vec![sunday.date()],
            None,
        )?;
        let note = SnowballOption::new(SnowballTerms::new(
            0.1,
            100.0,
            80.0,
            100.0,
            0.0,
            Date::new(2020, 1, 1)?.start_of_day(),
            expiry,
            [now, sunday, expiry]
                .map(|at| SnowballObservation::new(at, 110.0, 0.1))
                .into_iter()
                .collect::<Result<_>>()?,
            KnockInObservation::EveryTradingDay {
                observation_clock_time: clock,
            },
            calendar,
        ))?;
        let context = PricingContext::new(
            BlackScholesMertonParameters::new(0.0, 0.0, 0.2)?,
            100.0,
            now,
        )?;
        assert_eq!(
            future_event_times(&note, &context, true)?,
            [sunday, tuesday, expiry]
        );
        assert_eq!(
            future_event_times(&note, &context, false)?,
            [sunday, expiry]
        );
        let before = context.replace(crate::PricingContextChanges {
            valuation_time: Some(now.add_micros(-1)?),
            ..Default::default()
        })?;
        assert_eq!(
            future_event_times(&note, &before, true)?,
            [now, sunday, tuesday, expiry]
        );
        Ok(())
    }
}
