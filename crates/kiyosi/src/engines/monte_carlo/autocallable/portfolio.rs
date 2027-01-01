use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use super::super::{BLOCK_SIZE, BlockRunner, PathBlocks, skipped_sample_pair};
use super::{
    AutocallableNote, AutocallableTerms, CashEvent, Error, Moments, MonteCarloAutocallableEngine,
    MonteCarloSettings, PathPlan, PathStep, PricingContext, Result, Sample, SkippingPath,
    check_path_step, scaled_value, transition, unstable,
};
use crate::engines::deterministic;
use crate::instruments::autocallable::PortfolioVariation;
use crate::numerics::Sum;
use crate::{ObservationSchedule, TimeOfDay, Timestamp, TradingCalendar};

// Leave room for the next note's preparation and the request's Sobol table.
const BLOCKS_PER_WAVE: usize = 64;
const BATCH_BYTES: usize = 256 * 1024 * 1024;
const BATCH_WORK_LIMIT: u64 = 1_000_000_000;
const PLAN_RESERVATION: usize = 16;
const DAILY_GRID_SLOTS: usize = 4;
const DAILY_GRID_BYTES: usize = 2 * 1024 * 1024;
const SHARED_STEP_BYTES: usize =
    2 * size_of::<SharedInterval>() + size_of::<[f64; 2]>() + 4 * size_of::<usize>();

type IndexedPlan<'a, T> = (usize, PathPlan<'a, T>);

struct BatchWork(Cell<u64>);

impl BatchWork {
    fn charge(&self, settings: MonteCarloSettings, visits_per_path: u64) -> Result<()> {
        let visits = u64::from(settings.path_count.unsigned_abs()).saturating_mul(visits_per_path);
        self.charge_visits(visits)
    }

    fn charge_visits(&self, visits: u64) -> Result<()> {
        self.0.set(self.0.get().checked_sub(visits).ok_or_else(|| {
            Error::InvalidInput(
                "autocallable Monte Carlo batch exceeds one billion estimated path and note visits"
                    .into(),
            )
        })?);
        Ok(())
    }
}

pub(super) struct SparseEvents {
    key: u64,
    prefix_key: Option<u64>,
    events: Vec<(usize, CashEvent)>,
}

pub(super) struct SparsePath {
    pub steps: Arc<Vec<PathStep>>,
    pub events: SparseEvents,
    pub excursion: f64,
}

struct DailyGrid<'a> {
    expiry: Timestamp,
    calendar: &'a TradingCalendar,
    clock: TimeOfDay,
    dates: Vec<Timestamp>,
    steps: Arc<Vec<PathStep>>,
    key: u64,
    prefix_key: Option<u64>,
    excursion: f64,
}

fn calendar_key<T: AutocallableTerms>(
    note: &AutocallableNote<T>,
    charge: impl Fn(u64) -> Result<()>,
) -> Result<u64> {
    let calendar = note.calendar();
    charge(
        calendar
            .overrides()
            .map_or(0, |(_, closed, open)| (closed.len() + open.len()) as u64),
    )?;
    let mut key = DefaultHasher::new();
    note.observation_clock_time()
        .map(TimeOfDay::micros_since_midnight)
        .hash(&mut key);
    calendar.hash_key(&mut key)?;
    Ok(key.finish())
}

#[derive(Default)]
pub(super) struct DailyGrids<'a>(Vec<DailyGrid<'a>>);

impl<'a> DailyGrids<'a> {
    pub(super) fn prepare<T: AutocallableTerms>(
        &mut self,
        note: &'a AutocallableNote<T>,
        context: &PricingContext,
        settings: MonteCarloSettings,
        [rate, dividend, sigma]: [f64; 3],
        charge: impl Fn(u64) -> Result<()>,
    ) -> Result<Option<SparsePath>> {
        let Some(clock) = note.observation_clock_time() else {
            return Ok(None);
        };
        let expiry = note.expiry_time();
        let calendar = note.calendar();
        let valuation = context.valuation_time();
        let events = note.events();
        let first = events.partition_point(|record| record.time <= valuation);
        let events = &events[first..];
        let grid = if let Some(index) = self.0.iter().position(|grid| {
            grid.expiry == expiry && grid.clock == clock && grid.calendar == calendar
        }) {
            self.0.remove(index)
        } else {
            let max_days = DAILY_GRID_BYTES / (size_of::<Timestamp>() + size_of::<PathStep>());
            let days = valuation.date().days_until(expiry.date()).unsigned_abs() + 1;
            if days >= max_days as u64 {
                return Ok(None);
            }
            charge(3 * days + events.len() as u64)?;
            for record in events {
                crate::cancellation::check()?;
                if record.time != expiry && !note.daily_time(record.time, calendar) {
                    return Ok(None);
                }
            }
            let mut dates =
                ObservationSchedule::daily_times(valuation, expiry, calendar, false, clock)?;
            if dates.is_empty() {
                return Ok(None);
            }
            let maturity_on_grid = dates.last() == Some(&expiry);
            if !maturity_on_grid {
                dates.push(expiry);
            }
            if dates.capacity() * size_of::<Timestamp>() + dates.len() * size_of::<PathStep>()
                > DAILY_GRID_BYTES
            {
                return Ok(None);
            }
            let mut steps = settings.scheduled_steps::<PathStep>(dates.len())?;
            let mut previous = valuation;
            let mut excursion = 0.0;
            for &date in &dates {
                crate::cancellation::check()?;
                let (drift, diffusion, discount) = transition(
                    rate,
                    dividend,
                    sigma,
                    previous.years_until(date),
                    valuation.years_until(date),
                )?;
                excursion += drift.abs() + 20.0 * diffusion;
                steps.push(PathStep {
                    transition: [drift, diffusion, discount],
                    event: None,
                    observe_knock_in: note.daily_time(date, calendar),
                });
                previous = date;
            }
            let key = grid_key(&steps, true, false)?.0;
            let prefix_key = if maturity_on_grid {
                Some(calendar_key(note, &charge)?)
            } else {
                None
            };
            if self.0.len() == DAILY_GRID_SLOTS {
                self.0.remove(0);
            }
            DailyGrid {
                expiry,
                calendar,
                clock,
                dates,
                steps: Arc::new(steps),
                key,
                prefix_key,
                excursion,
            }
        };
        self.0.push(grid);
        let grid = self.0.last().expect("the daily grid was retained");
        charge(events.len() as u64)?;
        let mut sparse = Vec::with_capacity(events.len());
        for record in events {
            crate::cancellation::check()?;
            let Ok(index) = grid.dates.binary_search(&record.time) else {
                return Ok(None);
            };
            sparse.push((
                index,
                CashEvent::new(note, record, |level| {
                    crate::numerics::log_ratio(level, context.spot_price())
                }),
            ));
        }
        Ok(Some(SparsePath {
            steps: Arc::clone(&grid.steps),
            events: SparseEvents {
                key: grid.key,
                prefix_key: grid.prefix_key,
                events: sparse,
            },
            excursion: grid.excursion,
        }))
    }
}

pub(super) fn price_many<T: AutocallableTerms>(
    engine: MonteCarloAutocallableEngine,
    notes: &[&AutocallableNote<T>],
    context: &PricingContext,
    share_daily_grid: bool,
) -> Result<Vec<f64>> {
    crate::binding_support::validate_contract_batch_size(notes.len())?;
    if notes.len() < 2
        || share_daily_grid
            && notes
                .iter()
                .all(|note| note.observation_clock_time().is_some())
    {
        return price_batch(engine, notes, context, share_daily_grid);
    }
    let mut slots = HashMap::new();
    let mut distinct = Vec::new();
    let mut positions = Vec::with_capacity(notes.len());
    for &note in notes {
        crate::cancellation::check()?;
        // Daily groups can select a different estimator when their size changes.
        if share_daily_grid && note.observation_clock_time().is_some() {
            positions.push(distinct.len());
            distinct.push(note);
            continue;
        }
        let position = slots.entry(std::ptr::from_ref(note)).or_insert_with(|| {
            let position = distinct.len();
            distinct.push(note);
            position
        });
        positions.push(*position);
    }
    drop(slots);
    let quotes = price_batch(engine, &distinct, context, share_daily_grid)?;
    if distinct.len() == notes.len() {
        return Ok(quotes);
    }
    let mut prices = Vec::new();
    prices
        .try_reserve_exact(notes.len())
        .map_err(|_| Error::ComputationFailure("cannot reserve Monte Carlo batch output".into()))?;
    for position in positions {
        crate::cancellation::check()?;
        prices.push(quotes[position]);
    }
    Ok(prices)
}

fn price_batch<T: AutocallableTerms>(
    mut engine: MonteCarloAutocallableEngine,
    notes: &[&AutocallableNote<T>],
    context: &PricingContext,
    share_daily_grid: bool,
) -> Result<Vec<f64>> {
    let _sampling = super::super::sobol::RequestCache::new();
    let work = BatchWork(Cell::new(BATCH_WORK_LIMIT));
    let mut prices = Vec::new();
    prices
        .try_reserve_exact(notes.len())
        .map_err(|_| Error::ComputationFailure("cannot reserve Monte Carlo batch output".into()))?;
    prices.resize(notes.len(), 0.0);
    let market = crate::engines::flat_bsm(context)?;
    if market.2 == 0.0 {
        return price_deterministic(notes, context, prices, &work);
    }
    let mut groups: Vec<Vec<IndexedPlan<'_, T>>> = Vec::new();
    let mut index_by_grid: HashMap<(bool, u64), Vec<usize>> = HashMap::new();
    let mut index_by_calendar: HashMap<u64, Vec<usize>> = HashMap::new();
    let mut daily_grids = DailyGrids::default();
    let mut charged_grids = HashSet::new();
    let budget = BATCH_BYTES
        - if share_daily_grid {
            DAILY_GRID_SLOTS * DAILY_GRID_BYTES
        } else {
            0
        };
    let mut bytes = 0;
    for (index, note) in notes.iter().enumerate() {
        crate::cancellation::check()?;
        let plan = match engine.prepare_sample_on_grid::<_, PLAN_RESERVATION>(
            note,
            context,
            market,
            share_daily_grid.then_some(&mut daily_grids),
            |visits| work.charge_visits(visits),
        ) {
            Ok(Sample::Fixed(price)) => {
                prices[index] = price;
                continue;
            }
            Ok(Sample::Path(plan)) => plan,
            Err(Error::InvalidInput(_)) => {
                // A schedule may fit only as a scalar request.
                price_groups(
                    &mut groups,
                    engine,
                    context,
                    &mut prices,
                    share_daily_grid,
                    &work,
                )?;
                index_by_grid.clear();
                index_by_calendar.clear();
                charged_grids.clear();
                bytes = 0;
                let (price, seed) = scalar_quote(note, engine, context, &work)?;
                engine.settings.seed = seed.or(engine.settings.seed);
                prices[index] = price;
                continue;
            }
            Err(error) => return Err(error),
        };
        engine = engine.with_resolved_seed()?;
        // Portfolio kernels assume a single knock-in threshold across all dates.
        if matches!(plan.sampling, super::Sampling::Forward(_)) {
            prices[index] = scalar(&plan, engine, context, &work)?;
            continue;
        }
        if plan.shared_events.is_none() {
            work.charge_visits(2 * plan.steps.len() as u64)?;
        }
        let shared = share_daily_grid && plan.shared_daily_grid();
        let (key, plan_bytes) = key_and_workspace(&plan, engine.settings, shared)?;
        let grid = plan
            .shared_events
            .as_ref()
            .map(|_| Arc::as_ptr(&plan.steps));
        let grid_bytes = plan.steps.len() * (size_of::<PathStep>() + SHARED_STEP_BYTES);
        let mut charge = plan_bytes
            + grid
                .filter(|grid| !charged_grids.contains(grid))
                .map_or(0, |_| grid_bytes);
        if bytes > budget.saturating_sub(charge) {
            price_groups(
                &mut groups,
                engine,
                context,
                &mut prices,
                share_daily_grid,
                &work,
            )?;
            index_by_grid.clear();
            index_by_calendar.clear();
            charged_grids.clear();
            bytes = 0;
            charge = plan_bytes + grid.map_or(0, |_| grid_bytes);
        }
        if charge > budget {
            prices[index] = scalar(&plan, engine, context, &work)?;
            continue;
        }
        if let Some(grid) = grid {
            charged_grids.insert(grid);
        }
        let prefix_key = plan
            .shared_events
            .as_ref()
            .and_then(|events| events.prefix_key);
        let key = (prefix_key.is_some(), key);
        let exact = index_by_grid.get(&key).into_iter().flatten().copied();
        let prefixes = prefix_key
            .and_then(|key| index_by_calendar.get(&key))
            .into_iter()
            .flatten()
            .copied()
            .filter(|&candidate| groups[candidate][0].1.steps.len() != plan.steps.len());
        let mut matched = None;
        for candidate in exact.chain(prefixes) {
            // Preserve the earliest matching group when both indexes have a match.
            if matched.is_some_and(|first| candidate >= first) {
                continue;
            }
            let base = &groups[candidate][0].1;
            if !shared || !Arc::ptr_eq(&base.steps, &plan.steps) {
                let steps = base.steps.len().min(plan.steps.len()) as u64;
                work.charge_visits(if shared { steps } else { 3 * steps })?;
            }
            if if shared {
                base.same_daily_grid(&plan)?
            } else {
                base.shares_portfolio_grid(&plan)?
            } {
                matched = Some(candidate);
            }
        }
        let group = matched.unwrap_or_else(|| {
            index_by_grid.entry(key).or_default().push(groups.len());
            if let Some(prefix_key) = prefix_key {
                index_by_calendar
                    .entry(prefix_key)
                    .or_default()
                    .push(groups.len());
            }
            groups.push(Vec::new());
            groups.len() - 1
        });
        groups[group].push((index, plan));
        bytes += charge;
    }
    price_groups(
        &mut groups,
        engine,
        context,
        &mut prices,
        share_daily_grid,
        &work,
    )?;
    Ok(prices)
}

fn price_deterministic<T: AutocallableTerms>(
    notes: &[&AutocallableNote<T>],
    context: &PricingContext,
    mut prices: Vec<f64>,
    work: &BatchWork,
) -> Result<Vec<f64>> {
    for (note, price) in notes.iter().zip(&mut prices) {
        crate::cancellation::check()?;
        *price = deterministic::autocallable_with_work_check(note, context, |visits| {
            work.charge_visits(visits)
        })?;
    }
    Ok(prices)
}

#[test]
fn stochastic_portfolio_budgets_fixed_payment_preparation() -> Result<()> {
    use crate::{
        BlackScholesMertonParameters, CouponObservation, Date, KnockInObservation,
        KnockOutObservation, PhoenixOption, PhoenixTerms, PricingContextChanges,
    };

    let start = Date::new(2025, 1, 2)?.start_of_day();
    let middle = start.add_days(1)?;
    let end = start.add_days(2)?;
    let note = PhoenixOption::new(PhoenixTerms::new(
        0.01,
        100.0,
        80.0,
        100.0,
        100.0,
        start,
        end,
        vec![KnockOutObservation::new(end, 110.0)?],
        vec![
            CouponObservation::new(middle, 0.0)?,
            CouponObservation::new(end, 0.0)?,
        ],
        KnockInObservation::AtExpiry,
        TradingCalendar::all_days(),
    ))?;
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(0.0, 0.0, 0.2)?,
        100.0,
        start,
    )?;
    let engine = MonteCarloAutocallableEngine::default();
    assert!(matches!(
        scalar_quote(&note, engine, &context, &BatchWork(Cell::new(2))),
        Err(Error::InvalidInput(message)) if message.contains("path and note visits")
    ));
    let work = BatchWork(Cell::new(3));
    let (price, seed) = scalar_quote(&note, engine, &context, &work)?;
    assert!((price - 1.02).abs() < 1e-14);
    assert_eq!(seed, None);
    assert_eq!(work.0.get(), 0);

    let expiry = context.replace(PricingContextChanges {
        valuation_time: Some(end),
        ..Default::default()
    })?;
    let (price, seed) = scalar_quote(&note, engine, &expiry, &work)?;
    assert!((price - 1.01).abs() < 1e-14);
    assert_eq!(seed, None);
    Ok(())
}

#[test]
fn deterministic_portfolio_charges_schedule_work_before_replay() -> Result<()> {
    use crate::{
        BlackScholesMertonParameters, Date, KnockInObservation, PricingContextChanges,
        SnowballObservation, SnowballOption, SnowballTerms,
    };

    let start = Date::new(2025, 1, 2)?.start_of_day();
    let end = start.add_days(7)?;
    let note = SnowballOption::new(SnowballTerms::new(
        0.06,
        100.0,
        80.0,
        100.0,
        60.0,
        start,
        end,
        vec![SnowballObservation::new(end, 110.0, 0.08)?],
        KnockInObservation::EveryTradingDay {
            observation_clock_time: start.time_of_day(),
        },
        TradingCalendar::all_days(),
    ))?;
    let context = PricingContext::new(
        BlackScholesMertonParameters::new(0.0, 0.0, 0.0)?,
        100.0,
        start,
    )?;
    let work = BatchWork(Cell::new(30));
    let price = price_deterministic(&[&note], &context, vec![0.0], &work)?;
    assert!((price[0] - (1.0 + 0.06 * 7.0 / 365.0)).abs() < 1e-14);
    assert!(matches!(
        price_deterministic(&[&note], &context, vec![0.0], &work),
        Err(Error::InvalidInput(message)) if message.contains("path and note visits")
    ));
    let expired = note.replace(crate::SnowballOptionChanges {
        barrier_state: Some(Some(crate::AutocallableBarrierState::NoEvent)),
        ..Default::default()
    })?;
    let expiry = context.replace(PricingContextChanges {
        valuation_time: Some(end),
        ..Default::default()
    })?;
    assert_eq!(
        price_deterministic(&[&expired], &expiry, vec![0.0], &work)?,
        price
    );
    Ok(())
}

fn grid_key(steps: &[PathStep], shared: bool, bridge: bool) -> Result<(u64, usize)> {
    let mut key = DefaultHasher::new();
    steps.len().hash(&mut key);
    shared.hash(&mut key);
    if !shared {
        bridge.hash(&mut key);
    }
    let mut events = 0;
    for chunk in steps.chunks(1024) {
        crate::cancellation::check()?;
        for step in chunk {
            step.transition.map(f64::to_bits).hash(&mut key);
            step.observe_knock_in.hash(&mut key);
            if !shared {
                step.event.is_some().hash(&mut key);
            }
            events += usize::from(step.event.is_some());
        }
    }
    Ok((key.finish(), events))
}

fn key_and_workspace<T: AutocallableTerms>(
    plan: &PathPlan<'_, T>,
    settings: MonteCarloSettings,
    shared: bool,
) -> Result<(u64, usize)> {
    let (key, events) = if let Some(sparse) = &plan.shared_events {
        (sparse.key, sparse.events.len())
    } else {
        grid_key(&plan.steps, shared, plan.bridge().is_some())?
    };
    let schedule = if let Some(sparse) = &plan.shared_events {
        sparse.events.capacity() * size_of::<(usize, CashEvent)>()
    } else {
        std::mem::size_of_val(plan.steps.as_slice())
            + plan.bridge().map_or(0, |bridge| {
                std::mem::size_of_val(bridge.daily.as_slice())
                    + bridge.intervals.capacity() * size_of::<super::BridgeInterval>()
            })
    };
    let blocks = settings
        .sample_count()
        .div_ceil(BLOCK_SIZE)
        .min(BLOCKS_PER_WAVE);
    let bytes = schedule
        + if shared {
            // Buckets and packed events coexist while assembling the schedule.
            (events + 1) * (6 * size_of::<(usize, SharedAction)>() + size_of::<EventWord>())
                + 2 * size_of::<(f64, usize)>()
                + (blocks + 1) * size_of::<Option<Sum>>()
                + blocks * size_of::<usize>()
                + if plan.shared_events.is_none() {
                    plan.steps.len() * SHARED_STEP_BYTES
                } else {
                    0
                }
        } else {
            events * size_of::<Event>()
        }
        + (blocks + 1) * size_of::<Moments>()
        + blocks * (size_of::<Lane>() + size_of::<usize>())
        + 2 * size_of::<IndexedPlan<'_, T>>();
    Ok((key, bytes))
}

fn scalar<T: AutocallableTerms>(
    plan: &PathPlan<'_, T>,
    engine: MonteCarloAutocallableEngine,
    context: &PricingContext,
    work: &BatchWork,
) -> Result<f64> {
    if plan.shared_events.is_some() {
        // A singleton uses the ordinary estimator, including its bridge if eligible.
        return scalar_quote(plan.note, engine, context, work).map(|(price, _)| price);
    }
    sample_scalar(plan, engine.settings, work).map(|(price, _)| price)
}

fn scalar_quote<T: AutocallableTerms>(
    note: &AutocallableNote<T>,
    engine: MonteCarloAutocallableEngine,
    context: &PricingContext,
    work: &BatchWork,
) -> Result<(f64, Option<u64>)> {
    match engine.prepare_sample_on_grid::<_, 1>(
        note,
        context,
        crate::engines::flat_bsm(context)?,
        None,
        |visits| work.charge_visits(visits),
    )? {
        Sample::Fixed(price) => Ok((price, None)),
        Sample::Path(plan) => {
            let (price, seed) = sample_scalar(&plan, engine.settings, work)?;
            Ok((price, Some(seed)))
        }
    }
}

fn sample_scalar<T: AutocallableTerms>(
    plan: &PathPlan<'_, T>,
    settings: MonteCarloSettings,
    work: &BatchWork,
) -> Result<(f64, u64)> {
    work.charge(settings, plan.steps.len() as u64 + 1)?;
    let ([moment], _, seed) = plan.sample(settings, [plan], false, false)?;
    Ok((scaled_value(moment.scale, moment.mean, 0.0)?, seed))
}

fn price_groups<T: AutocallableTerms>(
    groups: &mut Vec<Vec<IndexedPlan<'_, T>>>,
    engine: MonteCarloAutocallableEngine,
    context: &PricingContext,
    prices: &mut [f64],
    share_daily_grid: bool,
    work: &BatchWork,
) -> Result<()> {
    for group in groups.drain(..) {
        crate::cancellation::check()?;
        let (index, base) = &group[0];
        if group.len() == 1 {
            prices[*index] = scalar(base, engine, context, work)?;
        } else {
            let shared = share_daily_grid && base.shared_daily_grid();
            if shared && group.len() >= 3 {
                price_coupon_families(&group, engine.settings, prices, work)?;
            } else {
                let notes = group.iter().collect::<Vec<_>>();
                Portfolio::new(&notes, shared)?.price(engine.settings, prices, work)?;
            }
        }
    }
    Ok(())
}

fn price_coupon_families<T: AutocallableTerms>(
    group: &[IndexedPlan<'_, T>],
    settings: MonteCarloSettings,
    prices: &mut [f64],
    work: &BatchWork,
) -> Result<()> {
    let mut by_key = HashMap::<_, Vec<usize>>::new();
    let mut families = Vec::<Vec<usize>>::new();
    for (index, (_, plan)) in group.iter().enumerate() {
        crate::cancellation::check()?;
        let candidates = by_key
            .entry(plan.family_key(PortfolioVariation::Coupon, work)?)
            .or_default();
        let mut family = None;
        for &candidate in &*candidates {
            if plan.note.shares_portfolio_terms(
                group[families[candidate][0]].1.note,
                PortfolioVariation::Coupon,
                plan.valuation,
            )? {
                family = Some(candidate);
                break;
            }
        }
        let family = family.unwrap_or_else(|| {
            candidates.push(families.len());
            families.push(Vec::new());
            families.len() - 1
        });
        families[family].push(index);
    }

    let mut simulated = vec![true; group.len()];
    let mut strips = Vec::new();
    let coupon = |index: usize| group[index].1.note.portfolio_coupon();
    for family in families.iter().filter(|family| family.len() >= 3) {
        crate::cancellation::check()?;
        let mut low = family[0];
        let mut high = family[1];
        if coupon(low) > coupon(high) {
            std::mem::swap(&mut low, &mut high);
        }
        for &index in &family[2..] {
            check_path_step(index)?;
            if coupon(index) < coupon(low) {
                low = index;
            }
            if coupon(index) > coupon(high) {
                high = index;
            }
        }
        let width = coupon(high) - coupon(low);
        if width.is_finite() {
            strips.push((family, low, high, width));
            for &index in family {
                simulated[index] = index == low || index == high;
            }
        }
    }

    let sample = |simulated: &[bool], prices: &mut [f64]| {
        // Every family retains its event dates and thresholds in the union grid.
        let notes = group
            .iter()
            .zip(simulated)
            .filter_map(|(note, &simulate)| simulate.then_some(note))
            .collect::<Vec<_>>();
        price_shared(&notes, settings, prices, work)
    };
    sample(&simulated, prices)?;
    let mut retry = false;
    for (family, low, high, width) in strips {
        let [lower_price, upper_price] = [prices[group[low].0], prices[group[high].0]];
        for &index in family {
            crate::cancellation::check()?;
            if simulated[index] {
                continue;
            }
            // Subtracting a rounded weight from one can erase a small coupon spread.
            let value = if width > 0.0 {
                let current = coupon(index);
                [
                    lower_price * ((coupon(high) - current) / width),
                    upper_price * ((current - coupon(low)) / width),
                ]
            } else {
                [lower_price, 0.0]
            };
            let price = value[0] + value[1];
            let magnitude = value[0].abs() + value[1].abs();
            if !price.is_finite() || price.abs() < 1e-12 * magnitude {
                retry = true;
                simulated[index] = true;
            } else {
                prices[group[index].0] = price;
            }
        }
    }
    if retry {
        sample(&simulated, prices)?;
    }
    Ok(())
}

struct ThresholdStrip {
    levels: Vec<(f64, usize)>,
    offset: usize,
    variation: PortfolioVariation,
}

#[derive(Default)]
struct ThresholdSums {
    buckets: Vec<Option<Sum>>,
    touched: Vec<usize>,
}

impl ThresholdSums {
    fn add(&mut self, index: usize, term: f64) {
        self.buckets[index]
            .get_or_insert_with(|| {
                self.touched.push(index);
                Sum::default()
            })
            .add(term);
    }

    fn drain_into(&mut self, totals: &mut [Sum]) -> Result<()> {
        for (i, index) in self.touched.drain(..).enumerate() {
            check_path_step(i)?;
            if let Some(sum) = self.buckets[index].take() {
                totals[index].merge(sum);
            }
        }
        Ok(())
    }
}

fn price_shared<T: AutocallableTerms>(
    notes: &[&IndexedPlan<'_, T>],
    settings: MonteCarloSettings,
    prices: &mut [f64],
    work: &BatchWork,
) -> Result<()> {
    let scalar_lanes =
        |prices: &mut [f64]| Portfolio::new(notes, true)?.price(settings, prices, work);
    if notes.len() < 3 {
        return scalar_lanes(prices);
    }
    let mut selected = vec![false; notes.len()];
    let mut compressed = Vec::with_capacity(notes.len());
    let mut strips = Vec::with_capacity(notes.len());
    let mut offset = 0;
    for variation in [PortfolioVariation::KnockOut, PortfolioVariation::KnockIn] {
        for mut levels in threshold_families(notes, &selected, variation, work)? {
            if levels.len() < 3 {
                continue;
            }
            crate::cancellation::check()?;
            levels.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
            let representative = levels[0].1;
            for (i, (_, index)) in levels.iter_mut().enumerate() {
                check_path_step(i)?;
                selected[*index] = true;
                *index = notes[*index].0;
            }
            compressed.push(notes[representative]);
            let len = levels.len();
            strips.push(Some(ThresholdStrip {
                levels,
                offset,
                variation,
            }));
            offset += len;
        }
    }
    if offset == 0 {
        return scalar_lanes(prices);
    }
    for (i, (&note, selected)) in notes.iter().zip(selected).enumerate() {
        check_path_step(i)?;
        if !selected {
            compressed.push(note);
            strips.push(None);
        }
    }
    let result = Portfolio::new(&compressed, true)?
        .price_with_strips(settings, prices, &strips, offset, work);
    match result {
        Err(Error::ComputationFailure(_)) => scalar_lanes(prices),
        result => result,
    }
}

#[expect(
    clippy::float_cmp,
    reason = "The strip requires exactly matching cash flows and thresholds."
)]
fn threshold_families<T: AutocallableTerms>(
    notes: &[&IndexedPlan<'_, T>],
    selected: &[bool],
    variation: PortfolioVariation,
    work: &BatchWork,
) -> Result<Vec<Vec<(f64, usize)>>> {
    let mut by_key = HashMap::<_, Vec<usize>>::new();
    let mut families: Vec<Vec<(f64, usize)>> = Vec::new();
    for (index, ((_, plan), &selected)) in notes.iter().zip(selected).enumerate() {
        check_path_step(index)?;
        let Some(schedule) = plan.shared_events.as_ref().filter(|_| !selected) else {
            continue;
        };
        let level = if variation == PortfolioVariation::KnockOut {
            // Only a constant barrier with pure redemption events admits first-passage ranges.
            let Some(level) = schedule
                .events
                .first()
                .and_then(|(_, event)| event.knock_out)
            else {
                continue;
            };
            let mut constant = true;
            for (i, (_, event)) in schedule.events.iter().enumerate() {
                check_path_step(i)?;
                if event.knock_out != Some(level) || event.period_coupon != 0.0 {
                    constant = false;
                    break;
                }
            }
            constant.then_some(level)
        } else {
            plan.knock_in.filter(|_| !plan.state.knocked_in)
        };
        let Some(level) = level.filter(|level| level.is_finite()) else {
            continue;
        };
        let candidates = by_key.entry(plan.family_key(variation, work)?).or_default();
        let mut family = None;
        for &candidate in &*candidates {
            let reference = &notes[families[candidate][0].1].1;
            // Shared grids already match through the shorter maturity, even after cache eviction.
            if plan.steps.len() == reference.steps.len()
                && (variation != PortfolioVariation::KnockOut
                    || (plan.state.coupon == reference.state.coupon
                        && plan.state.knocked_in == reference.state.knocked_in))
                && plan
                    .note
                    .shares_portfolio_terms(reference.note, variation, plan.valuation)?
            {
                family = Some(candidate);
                break;
            }
        }
        let family = family.unwrap_or_else(|| {
            candidates.push(families.len());
            families.push(Vec::new());
            families.len() - 1
        });
        families[family].push((level, index));
    }
    Ok(families)
}

struct Portfolio<'a, 'b, T: AutocallableTerms> {
    notes: &'a [&'a IndexedPlan<'b, T>],
    base: &'a PathPlan<'b, T>,
    events: Vec<Event>,
    shared: Option<SharedEvents>,
    expiry_discount: f64,
}

struct SharedEvents {
    events: Vec<(usize, SharedAction)>,
    words: Vec<EventWord>,
    intervals: Vec<SharedInterval>,
    daily: Vec<[f64; 2]>,
    barriers: Vec<(f64, usize)>,
}

struct EventWord {
    index: usize,
    start: usize,
    lanes: usize,
    second: usize,
}

fn lane_bit(index: usize) -> (usize, usize) {
    let width = usize::BITS as usize;
    (index / width, 1 << (index % width))
}

enum SharedAction {
    Cash(Event),
    Maturity(f64),
}

struct SharedInterval {
    step: usize,
    end: usize,
    word_end: usize,
    drift: f64,
    diffusion: f64,
}

impl<T: AutocallableTerms> PathPlan<'_, T> {
    fn family_key(&self, variation: PortfolioVariation, work: &BatchWork) -> Result<(u64, u64)> {
        let calendar = match self
            .shared_events
            .as_ref()
            .and_then(|events| events.prefix_key)
        {
            Some(key) => key,
            None => calendar_key(self.note, |visits| work.charge_visits(visits))?,
        };
        Ok((
            calendar,
            self.note.portfolio_family_key(variation, self.valuation)?,
        ))
    }

    fn shared_daily_grid(&self) -> bool {
        self.shared_events.is_some() || self.steps.iter().any(|step| step.observe_knock_in)
    }

    fn same_daily_grid(&self, other: &Self) -> Result<bool> {
        if Arc::ptr_eq(&self.steps, &other.steps) {
            return Ok(true);
        }
        if self.steps.len() != other.steps.len() {
            let aligned = |plan: &Self| {
                plan.shared_events
                    .as_ref()
                    .is_some_and(|events| events.prefix_key.is_some())
            };
            if !aligned(self)
                || !aligned(other)
                || self.note.calendar() != other.note.calendar()
                || self.note.observation_clock_time() != other.note.observation_clock_time()
            {
                return Ok(false);
            }
        }
        for (left, right) in self.steps.chunks(1024).zip(other.steps.chunks(1024)) {
            crate::cancellation::check()?;
            if left.iter().zip(right).any(|(a, b)| {
                a.transition.map(f64::to_bits) != b.transition.map(f64::to_bits)
                    || a.observe_knock_in != b.observe_knock_in
            }) {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

impl SharedEvents {
    fn new<T: AutocallableTerms>(
        notes: &[&IndexedPlan<'_, T>],
        base: &PathPlan<'_, T>,
    ) -> Result<Self> {
        let steps = &base.steps;
        let mut ends = Vec::with_capacity(steps.len());
        let mut events = Vec::new();
        let mut buckets = Vec::with_capacity(steps.len());
        let mut barriers = Vec::with_capacity(notes.len());
        buckets.resize_with(steps.len(), Vec::new);
        for (lane, (_, note)) in notes.iter().enumerate() {
            check_path_step(lane)?;
            if let Some(level) = note.knock_in.filter(|_| !note.state.knocked_in) {
                barriers.push((level, lane));
            }
            if let Some(sparse) = &note.shared_events {
                for (i, &(step, event)) in sparse.events.iter().enumerate() {
                    check_path_step(i)?;
                    buckets[step].push((
                        lane,
                        SharedAction::Cash(Event::new(event, steps[step].transition[2])),
                    ));
                }
            } else {
                for (i, (step, bucket)) in note.steps.iter().zip(&mut buckets).enumerate() {
                    check_path_step(i)?;
                    if let Some(event) = step.event {
                        bucket.push((
                            lane,
                            SharedAction::Cash(Event::new(event, step.transition[2])),
                        ));
                    }
                }
            }
            let maturity = note.steps.len() - 1;
            buckets[maturity].push((lane, SharedAction::Maturity(steps[maturity].transition[2])));
        }
        let mut words: Vec<EventWord> = Vec::new();
        for (step, mut bucket) in buckets.into_iter().enumerate() {
            check_path_step(step)?;
            if bucket.len() >= 16 {
                let start = events.len();
                for (offset, &(lane, _)) in bucket.iter().enumerate() {
                    check_path_step(offset)?;
                    let (index, bit) = lane_bit(lane);
                    if let Some(last) = words
                        .last_mut()
                        .filter(|word| word.start >= start && word.index == index)
                    {
                        last.second |= last.lanes & bit;
                        last.lanes |= bit;
                    } else {
                        words.push(EventWord {
                            index,
                            start: start + offset,
                            lanes: bit,
                            second: 0,
                        });
                    }
                }
            }
            events.append(&mut bucket);
            ends.push((events.len(), words.len()));
        }
        let mut excursion = 0.0;
        for (index, step) in steps.iter().enumerate() {
            check_path_step(index)?;
            excursion += step.transition[0].abs() + 20.0 * step.transition[1];
        }
        let bridge =
            base.safe_returns.contains(&excursion) && base.safe_returns.contains(&-excursion);
        let mut intervals = Vec::new();
        let mut daily = Vec::new();
        let mut first = 0;
        let (mut previous, mut previous_word) = (0, 0);
        for (step, (end, word_end)) in ends.into_iter().enumerate() {
            check_path_step(step)?;
            if end == previous && step + 1 < steps.len() {
                continue;
            }
            if bridge && step - first >= 8 {
                if daily.is_empty() {
                    daily.resize(steps.len(), [0.0; 2]);
                }
                let [mut drift, width, _] = steps[step].transition;
                let mut variance = width * width;
                for index in (first..step).rev() {
                    check_path_step(index)?;
                    let [mean, width, _] = steps[index].transition;
                    let next = width.mul_add(width, variance);
                    daily[index] = [(width * width) / next, width * (variance / next).sqrt()];
                    drift += mean;
                    variance = next;
                }
                let diffusion = variance.sqrt();
                if diffusion.is_normal()
                    && drift.is_finite()
                    && daily[first..step]
                        .iter()
                        .all(|&[weight, width]| weight > 0.0 && width > 0.0)
                {
                    intervals.push(SharedInterval {
                        step,
                        end,
                        word_end,
                        drift,
                        diffusion,
                    });
                    first = step + 1;
                    previous = end;
                    previous_word = word_end;
                    continue;
                }
            }
            for (index, transition) in steps.iter().enumerate().take(step + 1).skip(first) {
                check_path_step(index)?;
                let [drift, diffusion, _] = transition.transition;
                intervals.push(SharedInterval {
                    step: index,
                    end: if index == step { end } else { previous },
                    word_end: if index == step {
                        word_end
                    } else {
                        previous_word
                    },
                    drift,
                    diffusion,
                });
            }
            first = step + 1;
            previous = end;
            previous_word = word_end;
        }
        barriers.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        crate::cancellation::check()?;
        Ok(Self {
            events,
            words,
            intervals,
            daily,
            barriers,
        })
    }
}

struct Event {
    knock_out: Option<f64>,
    coupon_barrier: f64,
    payments: [[f64; 2]; 2],
}

impl Event {
    fn new(event: CashEvent, discount: f64) -> Self {
        Self {
            knock_out: event.knock_out,
            coupon_barrier: event.coupon_barrier,
            // Defer unrepresentable cashflows until a path actually pays them.
            payments: [false, true].map(|hit| {
                [false, true].map(|due| {
                    event
                        .discounted_payment(due, hit, discount)
                        .unwrap_or(f64::NAN)
                })
            }),
        }
    }

    fn pay(&self, lane: &mut Lane, log_return: f64) -> Result<bool> {
        let hit = self.knock_out.is_some_and(|level| log_return >= level);
        let due = log_return >= self.coupon_barrier;
        lane.cash += self.payments[usize::from(hit)][usize::from(due)];
        if !lane.cash.is_finite() {
            return Err(unstable());
        }
        Ok(hit)
    }
}

#[derive(Clone, Copy)]
struct Lane {
    cash: f64,
    monitoring: Option<f64>,
    knocked_in: bool,
    terminated: bool,
    next_threshold: usize,
}

impl<'a, 'b, T: AutocallableTerms> Portfolio<'a, 'b, T> {
    fn new(notes: &'a [&'a IndexedPlan<'b, T>], shared: bool) -> Result<Self> {
        let base = &notes[0].1;
        let expiry_discount = base
            .steps
            .last()
            .expect("an active path has an expiry step")
            .transition[2];
        if shared {
            let base = notes
                .iter()
                .map(|(_, plan)| plan)
                .max_by_key(|plan| plan.steps.len())
                .expect("the portfolio has a base note");
            return Ok(Self {
                notes,
                base,
                events: Vec::new(),
                shared: Some(SharedEvents::new(notes, base)?),
                expiry_discount,
            });
        }
        let count = base
            .steps
            .iter()
            .filter(|step| step.event.is_some())
            .count()
            * notes.len();
        let mut events = Vec::with_capacity(count);
        for (i, step) in base.steps.iter().enumerate() {
            check_path_step(i)?;
            if step.event.is_some() {
                for (index, (_, plan)) in notes.iter().enumerate() {
                    check_path_step(index)?;
                    let event = plan.steps[i]
                        .event
                        .expect("compatible grids share event dates");
                    events.push(Event::new(event, step.transition[2]));
                }
            }
        }
        Ok(Self {
            notes,
            base,
            events,
            shared: None,
            expiry_discount,
        })
    }

    fn price(
        &self,
        settings: MonteCarloSettings,
        prices: &mut [f64],
        work: &BatchWork,
    ) -> Result<()> {
        self.price_with_strips(settings, prices, &[], 0, work)
    }

    fn price_with_strips(
        &self,
        settings: MonteCarloSettings,
        prices: &mut [f64],
        strips: &[Option<ThresholdStrip>],
        buckets: usize,
        work: &BatchWork,
    ) -> Result<()> {
        let base = self.base;
        let dimensions = base.steps.len();
        let lanes = self.notes.len();
        // Charge the shared grid, each simulated lane, and the packed cash-flow actions.
        let lane_visits = 3 * lanes as u64;
        let event_visits = if let Some(shared) = &self.shared {
            let mut visits = shared.events.len() as u64 + shared.words.len() as u64;
            if !strips.is_empty() {
                for chunk in shared.events.chunks(1024) {
                    crate::cancellation::check()?;
                    for (lane, _) in chunk {
                        if let Some(strip) = &strips[*lane] {
                            visits += u64::from(strip.levels.len().ilog2()) + 2;
                        }
                    }
                }
            }
            visits
        } else {
            let bridge_visits = base
                .bridge()
                .map_or(0, |bridge| 2 * bridge.intervals.len() as u64 * lanes as u64);
            self.events.len() as u64 + bridge_visits
        };
        work.charge(settings, dimensions as u64 + lane_visits + event_visits)?;
        let blocks = PathBlocks::new(settings, dimensions)?;
        let wave = blocks.count().min(BLOCKS_PER_WAVE);
        let mut partials: Vec<_> = (0..wave)
            .map(|_| {
                (
                    vec![Moments::default(); lanes],
                    Vec::with_capacity(lanes),
                    Vec::with_capacity(lanes),
                    ThresholdSums {
                        buckets: vec![None; buckets],
                        touched: Vec::with_capacity(buckets),
                    },
                )
            })
            .collect();
        let runner = BlockRunner::new(wave, settings.max_active_workers)?;
        let mut total = vec![Moments::default(); lanes];
        let mut adjustments = vec![Sum::default(); buckets];
        for start in (0..blocks.count()).step_by(wave) {
            let partials = &mut partials[..wave.min(blocks.count() - start)];
            runner.run(partials, |block, (moments, states, live, sums)| {
                moments.fill(Moments::default());
                blocks.sample(
                    start + block,
                    base.bridge().is_some() || self.shared.is_some(),
                    |draws, paired| {
                        skipped_sample_pair(draws, dimensions, paired, |path, _| {
                            if let Some(events) = &self.shared {
                                self.shared_payoffs(path, states, live, events, strips, sums)?;
                            } else {
                                self.payoffs(path, states, live)?;
                            }
                            for (moment, lane) in moments.iter_mut().zip(&*states) {
                                moment.add(lane.cash, false);
                            }
                            Ok(())
                        })
                    },
                )
            })?;
            // The original block indices and merge order make results independent of scheduling.
            for (partial, _, _, sums) in partials {
                crate::cancellation::check()?;
                sums.drain_into(&mut adjustments)?;
                for (total, &moment) in total.iter_mut().zip(&*partial) {
                    total.merge(moment, false);
                }
            }
        }
        for ((index, _), moment) in self.notes.iter().zip(total) {
            prices[*index] = scaled_value(moment.scale, moment.mean, 0.0)?;
        }
        let path_count = f64::from(settings.path_count);
        for strip in strips.iter().flatten() {
            let base = if strip.variation == PortfolioVariation::KnockOut {
                0.0
            } else {
                prices[strip.levels[0].1]
            };
            let mut prefix = Sum::default();
            for (i, &(_, index)) in strip.levels.iter().enumerate() {
                check_path_step(i)?;
                prefix.merge(adjustments[strip.offset + i]);
                let delta = prefix.total() / path_count;
                let price = base + delta;
                if !price.is_finite()
                    || (delta != 0.0 && price.abs() < 1e-10 * (base.abs() + delta.abs()))
                {
                    return Err(unstable());
                }
                prices[index] = price;
            }
        }
        Ok(())
    }

    fn reset_states(&self, states: &mut Vec<Lane>) -> Result<()> {
        states.clear();
        for (index, (_, plan)) in self.notes.iter().enumerate() {
            check_path_step(index)?;
            states.push(Lane {
                cash: plan.state.coupon,
                monitoring: (!plan.state.knocked_in).then_some(plan.knock_in).flatten(),
                knocked_in: plan.state.knocked_in,
                terminated: false,
                next_threshold: 0,
            });
        }
        Ok(())
    }

    fn shared_payoffs(
        &self,
        normals: &mut SkippingPath<'_, '_>,
        states: &mut Vec<Lane>,
        live: &mut Vec<usize>,
        schedule: &SharedEvents,
        strips: &[Option<ThresholdStrip>],
        sums: &mut ThresholdSums,
    ) -> Result<()> {
        self.reset_states(states)?;
        let base = self.base;
        let mut log_return = 0.0;
        let mut minimum = f64::INFINITY;
        let mut first = 0;
        let mut first_word = 0;
        let mut first_step = 0;
        live.clear();
        live.resize(states.len().div_ceil(usize::BITS as usize), usize::MAX);
        let mut remaining = states.len();
        let mut barriers = schedule.barriers.as_slice();
        for &SharedInterval {
            step,
            end,
            word_end,
            drift,
            diffusion,
        } in &schedule.intervals
        {
            check_path_step(step)?;
            let target = log_return + diffusion.mul_add(normals.normal(), drift);
            if first_step < step {
                let floor = live_floor(&mut barriers, states)?;
                for i in first_step..step {
                    if minimum < floor || floor == f64::INFINITY {
                        normals.skip(step - i);
                        break;
                    }
                    check_path_step(i)?;
                    let [weight, diffusion] = schedule.daily[i];
                    log_return += weight.mul_add(target - log_return, diffusion * normals.normal());
                    if base.steps[i].observe_knock_in {
                        minimum = minimum.min(log_return);
                    }
                }
            }
            log_return = target;
            base.validate_return(log_return)?;
            if base.steps[step].observe_knock_in {
                minimum = minimum.min(log_return);
            }
            let mut apply = |(index, action): &(usize, SharedAction), live: &mut [usize]| {
                let lane = &mut states[*index];
                if lane.terminated {
                    return Ok(());
                }
                let strip = strips.get(*index).and_then(Option::as_ref);
                let terminated = match action {
                    SharedAction::Cash(event) => {
                        if let Some(strip) =
                            strip.filter(|strip| strip.variation == PortfolioVariation::KnockOut)
                        {
                            let crossed = lane.next_threshold
                                + strip.levels[lane.next_threshold..]
                                    .partition_point(|&(level, _)| level <= log_return);
                            if crossed > lane.next_threshold {
                                let cash = lane.cash + event.payments[1][0];
                                if !cash.is_finite() {
                                    return Err(unstable());
                                }
                                sums.add(strip.offset + lane.next_threshold, cash);
                                if crossed < strip.levels.len() {
                                    sums.add(strip.offset + crossed, -cash);
                                }
                                lane.next_threshold = crossed;
                            }
                            crossed == strip.levels.len()
                        } else {
                            event.pay(lane, log_return)?
                        }
                    }
                    SharedAction::Maturity(discount) => {
                        let plan = &self.notes[*index].1;
                        let floor = if plan.expiry_knock_in {
                            minimum.min(log_return)
                        } else {
                            minimum
                        };
                        knock_in(lane, floor);
                        let cash = lane.cash
                            + plan.discounted_terminal(log_return, lane.knocked_in, *discount)?;
                        if !cash.is_finite() {
                            return Err(unstable());
                        }
                        if let Some(strip) =
                            strip.filter(|strip| strip.variation == PortfolioVariation::KnockOut)
                        {
                            sums.add(strip.offset + lane.next_threshold, cash);
                        } else {
                            if let Some(strip) = strip.filter(|_| !lane.knocked_in) {
                                let start =
                                    strip.levels.partition_point(|&(level, _)| level <= floor);
                                if start < strip.levels.len() {
                                    let hit = lane.cash
                                        + plan.discounted_terminal(log_return, true, *discount)?;
                                    let difference = hit - cash;
                                    if !difference.is_finite() {
                                        return Err(unstable());
                                    }
                                    sums.add(strip.offset + start, difference);
                                }
                            }
                            lane.cash = cash;
                        }
                        true
                    }
                };
                if terminated {
                    lane.terminated = true;
                    let (word, bit) = lane_bit(*index);
                    live[word] &= !bit;
                    remaining -= 1;
                }
                Ok(())
            };
            if first_word == word_end {
                for (i, event) in schedule.events[first..end].iter().enumerate() {
                    check_path_step(i)?;
                    apply(event, live)?;
                }
            } else {
                for (i, word) in schedule.words[first_word..word_end].iter().enumerate() {
                    check_path_step(i)?;
                    let mut active = live[word.index] & word.lanes;
                    if active == word.lanes {
                        let count = (word.lanes.count_ones() + word.second.count_ones()) as usize;
                        for event in &schedule.events[word.start..word.start + count] {
                            apply(event, live)?;
                        }
                    } else {
                        while active != 0 {
                            let bit = 1 << active.trailing_zeros();
                            active &= active - 1;
                            let below = bit - 1;
                            // Each lane has one cash or maturity record, or both in that order.
                            let position = word.start
                                + ((word.lanes & below).count_ones()
                                    + (word.second & below).count_ones())
                                    as usize;
                            apply(&schedule.events[position], live)?;
                            if word.second & bit != 0 {
                                apply(&schedule.events[position + 1], live)?;
                            }
                        }
                    }
                }
            }
            if remaining == 0 {
                return Ok(());
            }
            first = end;
            first_word = word_end;
            first_step = step + 1;
        }
        Err(unstable())
    }

    fn payoffs(
        &self,
        normals: &mut SkippingPath<'_, '_>,
        states: &mut Vec<Lane>,
        live: &mut Vec<usize>,
    ) -> Result<()> {
        self.reset_states(states)?;
        live.clear();
        live.extend(0..states.len());
        let base = &self.notes[0].1;
        let mut events = self.events.chunks_exact(states.len());
        let mut log_return = 0.0;
        let mut minimum = f64::INFINITY;
        if let Some(bridge) = base.bridge() {
            let mut start = 0;
            for (index, interval) in bridge.intervals.iter().enumerate() {
                check_path_step(index)?;
                let target =
                    log_return + interval.diffusion.mul_add(normals.normal(), interval.drift);
                minimum = f64::INFINITY;
                if let Some(floor) = live
                    .iter()
                    .filter_map(|&index| states[index].monitoring)
                    .reduce(f64::min)
                {
                    for (offset, &[weight, diffusion]) in
                        bridge.daily[start..interval.end].iter().enumerate()
                    {
                        let i = start + offset;
                        if minimum < floor {
                            normals.skip(interval.end - i);
                            break;
                        }
                        check_path_step(i)?;
                        log_return +=
                            weight.mul_add(target - log_return, diffusion * normals.normal());
                        minimum = minimum.min(log_return);
                    }
                } else {
                    normals.skip(interval.end - start);
                }
                log_return = target;
                start = interval.end + 1;
                let step = &base.steps[interval.end];
                if step.observe_knock_in {
                    minimum = minimum.min(log_return);
                }
                if let Some(events) = step.event.and_then(|_| events.next()) {
                    observe(states, live, events, log_return, minimum)?;
                } else {
                    for &index in &*live {
                        knock_in(&mut states[index], minimum);
                    }
                }
                if live.is_empty() {
                    break;
                }
            }
            minimum = f64::INFINITY;
        } else {
            for (index, step) in base.steps.iter().enumerate() {
                check_path_step(index)?;
                let [drift, diffusion, _] = step.transition;
                log_return += diffusion.mul_add(normals.normal(), drift);
                base.validate_return(log_return)?;
                if step.observe_knock_in {
                    minimum = minimum.min(log_return);
                }
                if let Some(events) = step.event.and_then(|_| events.next()) {
                    observe(states, live, events, log_return, f64::INFINITY)?;
                    if live.is_empty() {
                        break;
                    }
                }
            }
        }
        for (position, &index) in live.iter().enumerate() {
            check_path_step(position)?;
            let plan = &self.notes[index].1;
            let lane = &mut states[index];
            let floor = if plan.expiry_knock_in {
                minimum.min(log_return)
            } else {
                minimum
            };
            knock_in(lane, floor);
            lane.cash +=
                plan.discounted_terminal(log_return, lane.knocked_in, self.expiry_discount)?;
            if !lane.cash.is_finite() {
                return Err(unstable());
            }
        }
        Ok(())
    }
}

fn knock_in(lane: &mut Lane, minimum: f64) {
    if lane.monitoring.is_some_and(|level| minimum < level) {
        lane.monitoring = None;
        lane.knocked_in = true;
    }
}

fn live_floor(barriers: &mut &[(f64, usize)], states: &[Lane]) -> Result<f64> {
    let mut skipped = 0;
    while let Some((&(level, lane), rest)) = barriers.split_first() {
        if !states[lane].terminated {
            return Ok(level);
        }
        check_path_step(skipped)?;
        skipped += 1;
        *barriers = rest;
    }
    Ok(f64::INFINITY)
}

fn observe(
    states: &mut [Lane],
    live: &mut Vec<usize>,
    events: &[Event],
    log_return: f64,
    minimum: f64,
) -> Result<()> {
    let mut survivors = 0;
    for position in 0..live.len() {
        check_path_step(position)?;
        let index = live[position];
        let lane = &mut states[index];
        let event = &events[index];
        knock_in(lane, minimum);
        if !event.pay(lane, log_return)? {
            if survivors != position {
                live[survivors] = index;
            }
            survivors += 1;
        }
    }
    live.truncate(survivors);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        BlackScholesMertonParameters, Date, KnockInObservation, SnowballObservation,
        SnowballOption, SnowballTerms,
    };

    fn daily_terms() -> Result<SnowballTerms> {
        let start = Date::new(2025, 1, 1)?.start_of_day();
        let end = start.add_days(2)?;
        Ok(SnowballTerms::new(
            0.06,
            100.0,
            80.0,
            100.0,
            60.0,
            start,
            end,
            vec![SnowballObservation::new(end, 110.0, 0.08)?],
            KnockInObservation::EveryTradingDay {
                observation_clock_time: start.time_of_day(),
            },
            TradingCalendar::weekdays(),
        ))
    }

    #[test]
    fn family_matching_ignores_only_events_before_valuation() -> Result<()> {
        let mut terms = daily_terms()?;
        terms.barrier_state = Some(crate::AutocallableBarrierState::NoEvent);
        let note = SnowballOption::new(terms.clone())?;
        let observation = terms.effective_time.add_days(1)?;
        terms
            .autocall_observations
            .insert(0, SnowballObservation::new(observation, 110.0, 0.08)?);
        let other = SnowballOption::new(terms)?;
        for variation in [
            PortfolioVariation::Coupon,
            PortfolioVariation::KnockIn,
            PortfolioVariation::KnockOut,
        ] {
            for (valuation, matches) in [(observation, false), (observation.add_micros(1)?, true)] {
                assert_eq!(
                    note.portfolio_family_key(variation, valuation)?
                        == other.portfolio_family_key(variation, valuation)?,
                    matches
                );
                assert_eq!(
                    note.shares_portfolio_terms(&other, variation, valuation)?,
                    matches
                );
            }
        }
        Ok(())
    }

    #[test]
    fn family_keys_distinguish_calendars_and_observation_clocks() -> Result<()> {
        let terms = daily_terms()?;
        let context = PricingContext::new(
            BlackScholesMertonParameters::new(0.0, 0.0, 0.2)?,
            100.0,
            terms.effective_time,
        )?;
        let engine = MonteCarloAutocallableEngine::default();
        let mut keys = HashSet::new();
        for (day, hour) in [(6, 0), (7, 0), (6, 1)] {
            let note = SnowballOption::new(SnowballTerms {
                calendar: TradingCalendar::custom(
                    TradingCalendar::weekdays(),
                    vec![Date::new(2025, 1, day)?],
                    vec![],
                    None,
                )?,
                knock_in_observation: KnockInObservation::EveryTradingDay {
                    observation_clock_time: TimeOfDay::new(hour, 0, 0, 0)?,
                },
                ..terms.clone()
            })?;
            let Sample::Path(plan) = engine.prepare_sample_on_grid::<_, 1>(
                &note,
                &context,
                crate::engines::flat_bsm(&context)?,
                Some(&mut DailyGrids::default()),
                |_| Ok(()),
            )?
            else {
                panic!("expected a stochastic path");
            };
            // A maturity on the daily grid already has a cached calendar key.
            let work = BatchWork(Cell::new(u64::from(hour != 0)));
            assert!(keys.insert(plan.family_key(PortfolioVariation::Coupon, &work)?));
        }
        Ok(())
    }

    #[test]
    fn live_barrier_cursor_advances_when_lowest_note_terminates() -> Result<()> {
        let barriers = [(-0.4, 2), (-0.3, 0), (-0.2, 1)];
        let mut remaining = barriers.as_slice();
        let mut states = std::array::from_fn::<_, 3, _>(|_| Lane {
            cash: 0.0,
            monitoring: None,
            knocked_in: false,
            terminated: false,
            next_threshold: 0,
        });
        states[1].terminated = true;
        assert_eq!(
            live_floor(&mut remaining, &states)?.to_bits(),
            (-0.4_f64).to_bits()
        );
        states[2].terminated = true;
        assert_eq!(
            live_floor(&mut remaining, &states)?.to_bits(),
            (-0.3_f64).to_bits()
        );
        assert_eq!(remaining.len(), 2);
        states[0].terminated = true;
        assert_eq!(
            live_floor(&mut remaining, &states)?.to_bits(),
            f64::INFINITY.to_bits()
        );
        assert_eq!(remaining, []);
        Ok(())
    }
}
