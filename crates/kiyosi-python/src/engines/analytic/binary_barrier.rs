use crate::instruments::binary_barrier::{BinaryInstrument, with_binary};
use crate::market::PricingContext;
use pyo3::prelude::*;

fn short(
    instrument: &BinaryInstrument<'_>,
    context: &kiyosi::PricingContext,
) -> super::ShortPricing {
    let (schedule, at_expiry) = match instrument {
        BinaryInstrument::Binary(option) => (option.0.observation_schedule(), true),
        BinaryInstrument::Touch(option) => (
            option.0.observation_schedule(),
            option.0.settlement_timing() == kiyosi::SettlementTiming::AtExpiry,
        ),
    };
    super::short_barrier(
        schedule.map(kiyosi::ObservationSchedule::times),
        at_expiry,
        context,
    )
}

analytic_engine!(
    /// Flat-rate binary-barrier and single-touch analytics.
    ///
    /// A sole remaining expiry fixing uses the terminal payoff. Multiple remaining
    /// fixings use the Broadie-Glasserman-Kou (BGK) continuity correction based on
    /// their remaining spacing. The expiry fixing uses the contractual barrier.
    /// Binary knock-outs integrate the surviving payoff directly over narrow
    /// paying intervals.
    ///
    /// See Also
    /// --------
    /// BinaryBarrierOption : Supported contract.
    /// TouchOption : Supported contract.
    ///
    AnalyticBinaryBarrierEngine,
    BinaryInstrument<'_>,
    with_binary,
    |instrument, context| short(instrument, context)
);
