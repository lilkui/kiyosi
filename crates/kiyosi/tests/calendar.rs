use std::io::ErrorKind;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use kiyosi::{
    BusinessDayConvention, CancellationToken, Date, Error, ObservationSchedule, TradingCalendar,
};

fn day(year: i32, month: u32, day: u32) -> Date {
    Date::new(year, month, day).unwrap()
}

#[test]
fn explicit_observation_schedules_enforce_the_count_limit() -> kiyosi::Result<()> {
    const LIMIT: i64 = 1 << 22;
    let start = day(2025, 1, 1).start_of_day();
    let end = start.add_days(1)?;
    let calendar = TradingCalendar::all_days();
    let mut times = (0..LIMIT)
        .map(|offset| start.add_micros(offset))
        .collect::<kiyosi::Result<Vec<_>>>()?;
    let schedule = ObservationSchedule::new(times.clone(), start, end, &calendar)?;
    assert_eq!(schedule.times().last(), times.last());
    assert_eq!(schedule.len(), times.len());
    times.push(start.add_micros(LIMIT)?);
    assert!(matches!(
        ObservationSchedule::new(times, start, end, &calendar),
        Err(Error::InvalidInput(message)) if message.contains("4,194,304")
    ));
    assert!(matches!(
        ObservationSchedule::fixed_interval(
            start,
            start.add_days(LIMIT + 1)?,
            1,
            &calendar,
            start.time_of_day(),
        ),
        Err(Error::InvalidInput(message)) if message.contains("4,194,304")
    ));
    Ok(())
}

fn assert_calendar_interrupts_after_closed_candidate<T: std::fmt::Debug>(
    first: Date,
    operation: impl FnOnce(&TradingCalendar) -> kiyosi::Result<T>,
) -> kiyosi::Result<()> {
    let token = CancellationToken::default();
    let calls = Arc::new(AtomicUsize::new(0));
    let calendar = TradingCalendar::new(
        {
            let token = token.clone();
            let calls = Arc::clone(&calls);
            move |date| {
                calls.fetch_add(1, Ordering::Relaxed);
                if date == first {
                    token.cancel();
                }
                date != first
            }
        },
        365,
    )?;

    let result = token.run(|| {
        let result = operation(&calendar);
        assert_eq!(
            calls.load(Ordering::Relaxed),
            1,
            "cancellation must prevent a second calendar query"
        );
        assert!(
            matches!(&result, Err(Error::Io(error)) if error.kind() == ErrorKind::Interrupted),
            "the operation must return Interrupted, got {result:?}"
        );
        result
    });
    assert!(
        matches!(&result, Err(Error::Io(error)) if error.kind() == ErrorKind::Interrupted),
        "the cancelled request must return Interrupted, got {result:?}"
    );
    Ok(())
}

#[test]
fn calendar_searches_and_counts_stop_after_cancellation() -> kiyosi::Result<()> {
    let first = day(2025, 1, 2);
    let end = first.add_days(3)?;
    assert_calendar_interrupts_after_closed_candidate(first, |calendar| {
        calendar.adjust(first, BusinessDayConvention::Following)
    })?;
    assert_calendar_interrupts_after_closed_candidate(first, |calendar| {
        calendar.trading_days_between(first, end)
    })
}

#[test]
fn custom_calendar_observes_cancellation_during_construction() {
    let token = CancellationToken::default();
    let base = TradingCalendar::all_days();
    let closed = day(2025, 1, 2);
    let interrupted = token.run(|| {
        token.cancel();
        let result = TradingCalendar::custom(base.clone(), vec![closed], vec![], None);
        assert!(matches!(&result, Err(Error::Io(error)) if error.kind() == ErrorKind::Interrupted));
        result
    });
    assert!(matches!(interrupted, Err(Error::Io(error)) if error.kind() == ErrorKind::Interrupted));
    assert!(base.is_trading_day(closed));
}

#[test]
fn fixed_interval_schedule_interrupts_after_first_closed_candidate() -> kiyosi::Result<()> {
    let start = day(2025, 1, 2).start_of_day();
    let end = day(2025, 1, 5).start_of_day();
    assert_calendar_interrupts_after_closed_candidate(day(2025, 1, 3), |calendar| {
        ObservationSchedule::fixed_interval(start, end, 1, calendar, start.time_of_day())
    })
}

#[test]
fn monthly_schedule_interrupts_after_first_closed_candidate() -> kiyosi::Result<()> {
    let start = day(2025, 1, 2).start_of_day();
    let end = day(2025, 4, 2).start_of_day();
    assert_calendar_interrupts_after_closed_candidate(day(2025, 2, 2), |calendar| {
        ObservationSchedule::monthly(start, end, 1, calendar, start.time_of_day())
    })
}

#[test]
fn following_schedules_stop_on_the_last_supported_closed_date() -> kiyosi::Result<()> {
    let last = day(32767, 12, 31);
    let clock = kiyosi::TimeOfDay::new(0, 0, 0, 0)?;
    let end = last.at_time(kiyosi::TimeOfDay::new(1, 0, 0, 0)?);
    let calendar = TradingCalendar::custom(TradingCalendar::all_days(), vec![last], vec![], None)?;
    let fixed = ObservationSchedule::fixed_interval(
        last.add_days(-1)?.start_of_day(),
        end,
        1,
        &calendar,
        clock,
    )?;
    let monthly =
        ObservationSchedule::monthly(day(32767, 10, 31).start_of_day(), end, 2, &calendar, clock)?;
    assert!(fixed.is_empty());
    assert!(monthly.is_empty());
    Ok(())
}

#[test]
fn schedules_retain_calendars_for_contract_composition() -> kiyosi::Result<()> {
    use kiyosi::{BarrierOption, BarrierOptionTerms, BarrierType, OptionType, TimeOfDay};
    let start = day(2025, 1, 2).start_of_day();
    let end = day(2025, 1, 10).start_of_day();
    let saturday = day(2025, 1, 4).at_time(TimeOfDay::new(15, 0, 0, 0)?);
    let calendar = TradingCalendar::custom(
        TradingCalendar::weekdays(),
        vec![],
        vec![saturday.date()],
        None,
    )?;
    let schedule = ObservationSchedule::new(vec![saturday], start, end, &calendar)?;
    assert_eq!(schedule.calendar(), &calendar);
    assert_eq!(schedule.clone().calendar(), &calendar);
    let mut terms = BarrierOptionTerms::new(
        OptionType::Call,
        100.0,
        start,
        end,
        120.0,
        BarrierType::UpAndOut,
    );
    terms.observation_schedule = Some(schedule.clone());
    let option = BarrierOption::new(terms)?;
    let updated = option.replace(kiyosi::BarrierOptionChanges {
        calendar: Some(TradingCalendar::all_days()),
        ..Default::default()
    })?;
    assert_eq!(
        updated.observation_schedule().unwrap().calendar(),
        updated.calendar()
    );
    assert_eq!(option.observation_schedule().unwrap().calendar(), &calendar);
    for generated in [
        ObservationSchedule::fixed_interval(
            start,
            end,
            1,
            &calendar,
            TimeOfDay::new(15, 0, 0, 0)?,
        )?,
        ObservationSchedule::monthly(start, end, 1, &calendar, TimeOfDay::new(15, 0, 0, 0)?)?,
    ] {
        assert_eq!(generated.calendar(), &calendar);
    }
    Ok(())
}

#[test]
fn barrier_schedule_accessors_distinguish_continuous_and_scheduled_monitoring() -> kiyosi::Result<()>
{
    use kiyosi::*;
    let start = day(2025, 1, 3).start_of_day();
    let end = day(2025, 1, 4).start_of_day();
    let calendar = TradingCalendar::all_days();
    macro_rules! check {
        ($terms:expr, $constructor:path $(, $payout:expr)?) => {{
            let mut terms = $terms;
            terms.calendar = Some(calendar.clone());
            for times in [None, Some(vec![end])] {
                terms.observation_schedule = times.clone().map(|times| ObservationSchedule::new(times, start, end, &calendar)).transpose()?;
                let option = $constructor(terms.clone() $(, $payout)?)?;
                assert_eq!(option.observation_schedule().map(ObservationSchedule::times), times.as_deref());
                if let Some(schedule) = option.observation_schedule() {
                    assert_eq!(schedule.calendar(), &calendar);
                    terms.observation_schedule = Some(schedule.clone());
                    terms.calendar = None;
                    assert_eq!($constructor(terms.clone() $(, $payout)?)?, option);
                }
            }
        }};
    }
    check!(
        BarrierOptionTerms::new(
            OptionType::Call,
            100.0,
            start,
            end,
            120.0,
            BarrierType::UpAndOut
        ),
        BarrierOption::new
    );
    check!(
        DoubleBarrierOptionTerms::new(
            OptionType::Call,
            100.0,
            start,
            end,
            80.0,
            120.0,
            DoubleBarrierType::KnockOut
        ),
        DoubleBarrierOption::new
    );
    check!(
        BinaryBarrierTerms::new(
            OptionType::Call,
            100.0,
            start,
            end,
            120.0,
            BarrierType::UpAndOut
        ),
        BinaryBarrierOption::cash,
        10.0
    );
    check!(
        TouchOptionTerms::new(start, end, 120.0, BarrierType::UpAndIn),
        TouchOption::cash,
        10.0
    );
    check!(
        DoubleTouchOptionTerms::new(start, end, 80.0, 120.0, DoubleBarrierType::KnockIn),
        DoubleTouchOption::cash,
        10.0
    );
    Ok(())
}

#[test]
fn calendar_equality_preserves_normalized_overrides_and_predicate_identity() {
    let base = TradingCalendar::weekdays();
    let closed = day(2026, 10, 1);
    let open = day(2026, 10, 10);
    let left = TradingCalendar::custom(base.clone(), vec![closed; 2], vec![open], None).unwrap();
    let right = TradingCalendar::custom(base.clone(), vec![closed], vec![open; 2], None).unwrap();
    assert_eq!(left, right);
    assert_eq!(
        TradingCalendar::custom(base.clone(), vec![], vec![], None).unwrap(),
        base
    );
    assert_ne!(
        TradingCalendar::custom(base.clone(), vec![], vec![], Some(365)).unwrap(),
        base
    );
    assert_ne!(
        left,
        TradingCalendar::custom(base.clone(), vec![closed], vec![], None).unwrap()
    );
    assert_ne!(
        left,
        TradingCalendar::custom(base, vec![closed], vec![open], Some(365)).unwrap()
    );
    let nested = TradingCalendar::custom(left, vec![open], vec![closed], None).unwrap();
    assert_eq!(
        nested,
        TradingCalendar::custom(right, vec![open; 2], vec![closed], None).unwrap()
    );
    assert!(!nested.is_trading_day(open));
    assert!(nested.is_trading_day(closed));

    let predicate = TradingCalendar::new(|_| true, 252).unwrap();
    assert_eq!(predicate, predicate.clone());
    assert_eq!(
        TradingCalendar::custom(predicate.clone(), vec![], vec![], None).unwrap(),
        predicate
    );
    assert_ne!(predicate, TradingCalendar::new(|_| true, 252).unwrap());
}

#[test]
fn calendar_amendments_merge_overrides_with_latest_choices_and_preserve_the_base()
-> kiyosi::Result<()> {
    let closed = day(2026, 10, 1);
    let opened = day(2026, 10, 10);
    let extra = day(2026, 10, 2);
    let base = TradingCalendar::new(|_| true, 252)?;
    let original = TradingCalendar::custom(base.clone(), vec![closed], vec![opened], Some(260))?;
    let mut amended = original.clone();
    for _ in 0..500 {
        amended = TradingCalendar::custom(amended, vec![opened, extra], vec![closed], None)?;
    }
    let expected =
        TradingCalendar::custom(base.clone(), vec![extra, opened], vec![closed], Some(260))?;
    assert_eq!(amended, expected);
    let (underlying, closed_dates, open_dates) = amended.overrides().unwrap();
    assert_eq!(underlying, &base);
    assert_eq!(closed_dates, &[extra, opened]);
    assert_eq!(open_dates, &[closed]);
    assert_eq!(amended.trading_days_per_year(), 260);
    assert!(amended.is_trading_day(closed));
    assert!(!amended.is_trading_day(opened));
    assert!(!amended.is_trading_day(extra));
    assert!(!original.is_trading_day(closed));
    assert!(original.is_trading_day(opened));
    assert!(original.is_trading_day(extra));
    assert!(matches!(
        TradingCalendar::custom(amended.clone(), vec![closed], vec![closed], None),
        Err(Error::InvalidInput(_))
    ));
    assert_eq!(amended, expected);
    Ok(())
}

#[test]
fn custom_calendars_own_overrides_validate_and_retain_basis() {
    let base = TradingCalendar::default();
    let mut closed = vec![day(2026, 10, 2), day(2026, 10, 1), day(2026, 10, 1)];
    let calendar = TradingCalendar::custom(
        base.clone(),
        closed.clone(),
        vec![day(2026, 10, 10); 2],
        None,
    )
    .unwrap();
    closed.clear();
    assert_eq!(
        calendar
            .trading_days_between(day(2026, 10, 1), day(2026, 10, 12))
            .unwrap(),
        6
    );
    assert_eq!(calendar.trading_days_per_year(), 261);
    assert!(base.is_trading_day(day(2026, 10, 1)));
    assert!(!calendar.is_trading_day(day(2026, 10, 1)));
    assert!(calendar.is_trading_day(day(2026, 10, 10)));
    let layered = TradingCalendar::custom(
        calendar,
        vec![day(2026, 10, 10)],
        vec![day(2026, 10, 1)],
        Some(365),
    )
    .unwrap();
    assert!(!layered.is_trading_day(day(2026, 10, 10)));
    assert!(layered.is_trading_day(day(2026, 10, 1)));
    assert_eq!(layered.trading_days_per_year(), 365);
    for basis in [0, -1] {
        assert!(matches!(
            TradingCalendar::new(|_| true, basis).unwrap_err(),
            Error::InvalidInput(_)
        ));
        assert!(matches!(
            TradingCalendar::custom(base.clone(), vec![], vec![], Some(basis)).unwrap_err(),
            Error::InvalidInput(_)
        ));
    }
    let conflict = day(2026, 10, 1);
    assert!(matches!(
        TradingCalendar::custom(base, vec![conflict], vec![conflict], None).unwrap_err(),
        Error::InvalidInput(_)
    ));
}

#[test]
fn sse_history_forecast_and_fallback_follow_calendar_rules() {
    let sse = TradingCalendar::sse();
    assert_eq!(sse.trading_days_per_year(), 243);
    for date in [
        day(1996, 2, 29),
        day(2026, 2, 23),
        day(2027, 2, 12),
        day(2099, 6, 22),
        day(2031, 1, 4),
    ] {
        assert!(!sse.is_trading_day(date), "{date:?}");
    }
    for date in [day(2026, 2, 24), day(2031, 1, 2)] {
        assert!(sse.is_trading_day(date));
    }
    for date in [day(1990, 12, 25), day(2100, 2, 8)] {
        assert_eq!(
            sse.is_trading_day(date),
            TradingCalendar::default().is_trading_day(date)
        );
    }
}

#[test]
fn schedules_exclude_start_adjust_merge_and_clamp_months() {
    let weekdays = TradingCalendar::default();
    let fixed = ObservationSchedule::fixed_interval(
        time(2025, 1, 3),
        time(2025, 1, 7),
        1,
        &weekdays,
        (time(2025, 1, 3)).time_of_day(),
    )
    .unwrap();
    assert_eq!(fixed.times(), &[time(2025, 1, 6), time(2025, 1, 7)]);
    let monthly = ObservationSchedule::monthly(
        time(2025, 1, 31),
        time(2025, 4, 30),
        1,
        &weekdays,
        (time(2025, 1, 31)).time_of_day(),
    )
    .unwrap();
    assert_eq!(
        monthly.times(),
        &[time(2025, 2, 28), time(2025, 3, 31), time(2025, 4, 30)]
    );
    let monthly = ObservationSchedule::monthly(
        time(2025, 1, 1),
        time(2025, 3, 1),
        1,
        &weekdays,
        (time(2025, 1, 1)).time_of_day(),
    )
    .unwrap();
    assert_eq!(monthly.times(), &[time(2025, 2, 3)]);
    let reopening = time(2025, 4, 1);
    let calendar = TradingCalendar::new(move |date| date >= reopening.date(), 252).unwrap();
    for schedule in [
        ObservationSchedule::monthly(
            time(2025, 1, 1),
            time(2025, 4, 2),
            1,
            &calendar,
            (time(2025, 1, 1)).time_of_day(),
        )
        .unwrap(),
        ObservationSchedule::fixed_interval(
            time(2025, 1, 1),
            time(2025, 4, 2),
            31,
            &calendar,
            (time(2025, 1, 1)).time_of_day(),
        )
        .unwrap(),
    ] {
        assert_eq!(schedule.times(), &[reopening]);
    }
}

#[test]
fn schedule_validation_and_boundaries_preserve_error_timing() {
    let start = time(2025, 1, 1);
    let end = time(2025, 2, 1);
    let calendar = TradingCalendar::default();
    for interval in [0, -1, i64::MIN] {
        assert!(matches!(
            ObservationSchedule::fixed_interval(
                start,
                end,
                interval,
                &calendar,
                (start).time_of_day()
            )
            .unwrap_err(),
            Error::InvalidInput(_)
        ));
        assert!(matches!(
            ObservationSchedule::fixed_interval(
                end,
                start,
                interval,
                &calendar,
                (end).time_of_day()
            )
            .unwrap_err(),
            Error::InvalidInput(_)
        ));
    }
    for month in [0, -1, i32::MIN] {
        assert!(matches!(
            ObservationSchedule::monthly(start, end, month, &calendar, (start).time_of_day())
                .unwrap_err(),
            Error::InvalidInput(_)
        ));
        assert!(matches!(
            ObservationSchedule::monthly(end, start, month, &calendar, (end).time_of_day())
                .unwrap_err(),
            Error::InvalidInput(_)
        ));
    }
    for dates in [
        vec![end, start],
        vec![start, start],
        vec![time(2024, 12, 31)],
        vec![time(2025, 2, 2)],
    ] {
        assert!(matches!(
            ObservationSchedule::new(dates, start, end, &calendar).unwrap_err(),
            Error::InvalidInput(_)
        ));
    }
    assert!(matches!(
        ObservationSchedule::new(vec![time(2025, 1, 4)], start, end, &calendar).unwrap_err(),
        Error::InvalidInput(_)
    ));
    assert_eq!(
        ObservationSchedule::new(vec![start, end], start, end, &TradingCalendar::all_days())
            .unwrap()
            .times(),
        &[start, end]
    );
    assert!(
        ObservationSchedule::fixed_interval(start, start, 1, &calendar, (start).time_of_day())
            .unwrap()
            .is_empty()
    );
    assert!(
        ObservationSchedule::monthly(start, start, 1, &calendar, (start).time_of_day())
            .unwrap()
            .is_empty()
    );
    for (start, end) in [
        (start, end),
        (time(-32767, 1, 1), time(-32767, 1, 2)),
        (time(32767, 12, 30), time(32767, 12, 31)),
    ] {
        assert!(
            ObservationSchedule::fixed_interval(
                start,
                end,
                i64::MAX,
                &calendar,
                (start).time_of_day()
            )
            .unwrap()
            .is_empty()
        );
        assert!(
            ObservationSchedule::monthly(start, end, i32::MAX, &calendar, (start).time_of_day())
                .unwrap()
                .is_empty()
        );
    }
}

#[test]
fn schedule_validation_checks_structure_before_calendar_queries() -> kiyosi::Result<()> {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let calls = Arc::new(AtomicUsize::new(0));
    let calendar = TradingCalendar::new(
        {
            let calls = Arc::clone(&calls);
            move |_| {
                calls.fetch_add(1, Ordering::Relaxed);
                true
            }
        },
        252,
    )?;
    let start = time(2025, 1, 1);
    let end = time(2025, 1, 3);
    for (first, last, dates) in [
        (end, start, vec![]),
        (start, end, vec![end, start]),
        (start, end, vec![start, start]),
        (start, end, vec![start.add_micros(-1)?]),
        (start, end, vec![end.add_micros(1)?]),
    ] {
        assert!(matches!(
            ObservationSchedule::new(dates, first, last, &calendar),
            Err(Error::InvalidInput(_))
        ));
    }
    let schedule = ObservationSchedule::new(vec![end], start, end, &TradingCalendar::all_days())?;
    for (first, last) in [(end, start), (start, start)] {
        assert!(matches!(
            kiyosi::Accumulator::new(kiyosi::AccumulatorTerms {
                calendar: Some(calendar.clone()),
                knock_out_observation_schedule: Some(schedule.clone()),
                ..kiyosi::AccumulatorTerms::new(
                    100.0,
                    110.0,
                    1.0,
                    2.0,
                    first,
                    last,
                    first.time_of_day()
                )
            }),
            Err(Error::InvalidInput(_))
        ));
    }
    assert_eq!(calls.load(Ordering::Relaxed), 0);
    Ok(())
}

#[test]
fn closed_calendars_stop_at_domain_and_schedule_bounds() {
    let closed = TradingCalendar::new(|_| false, 252).unwrap();
    for (boundary, convention) in [
        (day(-32767, 1, 1), BusinessDayConvention::Preceding),
        (day(32767, 12, 31), BusinessDayConvention::Following),
    ] {
        assert!(matches!(
            closed.adjust(boundary, convention).unwrap_err(),
            Error::InvalidInput(_)
        ));
    }
    let start = time(32767, 12, 30);
    let end = time(32767, 12, 31);
    assert!(
        ObservationSchedule::fixed_interval(start, end, 1, &closed, (start).time_of_day())
            .unwrap()
            .is_empty()
    );
    assert!(
        ObservationSchedule::monthly(
            time(32767, 11, 30),
            end,
            1,
            &closed,
            (time(32767, 11, 30)).time_of_day()
        )
        .unwrap()
        .is_empty()
    );
    assert!(matches!(
        closed
            .trading_days_between(end.date(), start.date())
            .unwrap_err(),
        Error::InvalidInput(_)
    ));
    let end_only = TradingCalendar::new(move |date| date == end.date(), 1).unwrap();
    assert_eq!(
        ObservationSchedule::fixed_interval(start, end, 1, &end_only, (start).time_of_day())
            .unwrap()
            .times(),
        &[end]
    );
}

#[test]
fn predicate_calendar_clones_support_concurrent_reads() {
    let open = day(2026, 10, 10);
    let calendar = TradingCalendar::new(move |date| date == open, 1).unwrap();
    let cloned = calendar.clone();
    drop(calendar);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            let calendar = &cloned;
            scope.spawn(move || {
                assert!(calendar.is_trading_day(open));
                assert!(!calendar.is_trading_day(day(2026, 10, 9)));
                assert_eq!(calendar.trading_days_per_year(), 1);
            });
        }
    });
}

#[test]
fn calendars_count_half_open_ranges_and_adjust_both_directions() {
    let calendar = TradingCalendar::default();
    let start = day(2025, 1, 1);
    let end = day(2025, 1, 6);
    assert_eq!(calendar.trading_days_per_year(), 261);
    assert_eq!(
        calendar
            .trading_days_between(day(2024, 1, 1), day(2025, 1, 1))
            .unwrap(),
        262
    );
    assert_eq!(
        calendar
            .trading_year_fraction(day(2026, 1, 1), day(2027, 1, 1))
            .unwrap(),
        1.0
    );
    assert_eq!(calendar.trading_days_between(start, end).unwrap(), 3);
    assert_eq!(
        calendar.trading_year_fraction(start, end).unwrap(),
        3.0 / 261.0
    );
    assert_eq!(calendar.trading_days_between(start, start).unwrap(), 0);
    assert_eq!(
        calendar
            .adjust(day(2025, 1, 5), BusinessDayConvention::Following)
            .unwrap(),
        end
    );
    assert_eq!(
        calendar
            .adjust(day(2025, 1, 5), BusinessDayConvention::Preceding)
            .unwrap(),
        day(2025, 1, 3)
    );
    assert_eq!(TradingCalendar::all_days().trading_days_per_year(), 365);
    assert!(TradingCalendar::all_days().is_trading_day(day(2025, 1, 5)));
}

#[test]
fn calendar_override_components_borrow_normalized_owned_storage() {
    let closed = Date::new(2025, 1, 2).unwrap();
    let opened = Date::new(2025, 1, 4).unwrap();
    let calendar = TradingCalendar::custom(
        TradingCalendar::weekdays(),
        vec![closed, closed],
        vec![opened],
        Some(260),
    )
    .unwrap();
    let (base, closed_dates, open_dates) = calendar.overrides().unwrap();
    assert_eq!(base, &TradingCalendar::weekdays());
    assert_eq!(closed_dates, &[closed]);
    assert_eq!(open_dates, &[opened]);
    assert_eq!(calendar.trading_days_per_year(), 260);
    assert!(TradingCalendar::weekdays().overrides().is_none());
}

fn time(year: i32, month: u32, day_of_month: u32) -> kiyosi::Timestamp {
    day(year, month, day_of_month).start_of_day()
}

#[test]
fn indexed_calendar_counts_match_daily_membership() -> kiyosi::Result<()> {
    let start = day(2020, 1, 1);
    let end = day(2035, 1, 1);
    let sse = TradingCalendar::sse();
    let amended = TradingCalendar::custom(
        sse.clone(),
        vec![day(2024, 2, 9), day(2024, 2, 10)],
        vec![day(2024, 2, 11), day(2024, 2, 20)],
        Some(252),
    )?;
    for calendar in [
        TradingCalendar::all_days(),
        TradingCalendar::weekdays(),
        sse,
        amended,
    ] {
        let mut count = 0;
        let mut date = start;
        while date < end {
            count += i32::from(calendar.is_trading_day(date));
            date = date.add_days(1)?;
            assert_eq!(
                calendar.trading_days_between(start, date)?,
                count,
                "{calendar:?} through {date:?}"
            );
        }
    }
    Ok(())
}
