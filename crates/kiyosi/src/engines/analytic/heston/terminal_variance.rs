use super::{
    Complex64, HestonParameters, complex_expm1, difference_from_black, logrel_minus_one,
    small_reversion_coefficient,
};
use crate::numerics::{checked, discounted_product, log_add, scaled_cash};

/// The centered terminal log spot is V(T)/xi minus a fixed offset when
/// rho = 1 and kappa = xi/2. V(T)/xi follows a Poisson mixture of gamma laws.
#[derive(Clone, Copy)]
pub(super) struct TerminalVariance {
    elapsed: f64,
    scale: f64,
    initial: f64,
    shape: f64,
    offset: f64,
    poisson_mean: f64,
}

impl TerminalVariance {
    pub(super) fn new(model: &HestonParameters, time: f64) -> Option<Self> {
        let xi = model.vol_of_vol();
        let kappa = model.mean_reversion_speed();
        if model.correlation() < 1.0 || xi == 0.0 || (2.0 * kappa).to_bits() != xi.to_bits() {
            return None;
        }
        let elapsed = kappa * time;
        let scale = -(-elapsed).exp_m1();
        let initial = model.initial_variance() / xi;
        let shape = model.long_run_variance() / xi;
        let offset = model.long_run_variance().mul_add(0.5 * time, initial);
        if !offset.is_finite()
            || !elapsed.is_finite()
            || !shape.is_finite()
            || scale <= 0.0
            || (shape == 0.0 && model.long_run_variance() > 0.0)
        {
            return None;
        }
        Some(Self {
            elapsed,
            scale,
            initial,
            shape,
            offset,
            poisson_mean: (initial * (-elapsed).exp()) / scale,
        })
    }

    pub(super) fn strike_at_or_below_floor(self, moneyness: f64) -> bool {
        // Centered terminal log spot is bounded below by -offset.
        self.offset > 0.0 && moneyness >= self.offset
    }

    pub(super) fn exponential_price(
        self,
        spot: f64,
        strike: f64,
        moneyness: f64,
        [dividend, risk]: [f64; 2],
        sign: f64,
    ) -> Option<crate::Result<f64>> {
        // Zero initial variance and unit gamma shape give an exponential law
        // for V(T)/xi. The asset-weighted law is also exponential.
        let distance = self.offset - moneyness;
        if !distance.is_finite() {
            return None;
        }
        if distance <= 0.0 {
            let price = if sign > 0.0 {
                discounted_product(spot, -(-moneyness).exp_m1(), dividend)
            } else {
                0.0
            };
            return Some(checked(price));
        }
        let asset_tail = (distance / self.scale) * (-self.elapsed).exp();
        let price = if sign > 0.0 {
            discounted_product(spot, self.scale, dividend - asset_tail)
        } else if distance < 0.125 {
            // The put weight is x*exp(-x)*(exprel(x)-exprel(-asset_tail)).
            // Expand the two remainders separately near the support boundary.
            let cash_remainder = distance.ln() + small_reversion_coefficient(-distance).ln();
            let asset_remainder = if asset_tail < 0.125 {
                asset_tail.ln() + small_reversion_coefficient(asset_tail).ln()
            } else {
                (1.0 + (-asset_tail).exp_m1() / asset_tail).ln()
            };
            let weight = distance.ln() - distance + log_add(cash_remainder, asset_remainder);
            scaled_cash(strike, risk + weight)
        } else {
            let exprel = if asset_tail == 0.0 {
                1.0
            } else {
                -(-asset_tail).exp_m1() / asset_tail
            };
            let weight = -(-distance).exp_m1() - distance * (-distance).exp() * exprel;
            discounted_product(strike, weight, risk)
        };
        Some(checked(price))
    }

    pub(super) fn atom_overlap(
        self,
        spot: f64,
        strike: f64,
        moneyness: f64,
        [dividend, risk]: [f64; 2],
    ) -> f64 {
        if self.shape > 0.0 {
            return 0.0;
        }
        // The inverse transform of the atom is its probability times the
        // smaller of its discounted spot and discounted strike.
        if moneyness > self.offset {
            scaled_cash(strike, risk - self.poisson_mean)
        } else {
            scaled_cash(spot, dividend - self.offset - self.poisson_mean)
        }
    }

    pub(super) fn difference(self, variance: f64, frequency: f64) -> Complex64 {
        let z = Complex64::new(0.5, frequency);
        let w = -self.scale * z;
        let denominator = 1.0 + w;
        let q = frequency.mul_add(frequency, 0.25);
        // Combine the initial-variance term with its part of the offset.
        let initial = -(self.initial * self.scale) * q / denominator;
        let log_black = -0.5 * variance * q;
        if self.shape == 0.0 {
            let atom = (-self.offset * z - self.poisson_mean).exp();
            let increment = self.poisson_mean / denominator;
            if increment.norm_sqr() < 0.25 {
                return log_black.exp() - atom * complex_expm1(increment);
            }
            return difference_from_black(initial, log_black) + atom;
        }
        let immigration = if w.norm_sqr() < 0.015_625 {
            let remainder = if self.elapsed < 0.01 {
                -self.elapsed.powi(2) * small_reversion_coefficient(self.elapsed)
            } else {
                self.scale - self.elapsed
            };
            self.shape * (remainder * z - w * logrel_minus_one(w))
        } else {
            -self.shape * (self.elapsed * z + denominator.ln())
        };
        difference_from_black(initial + immigration, log_black)
    }

    pub(super) fn tail_modulus(self, frequency: f64) -> f64 {
        let margin = 64.0 * f64::EPSILON;
        let real = 1.0 - 0.5 * self.scale;
        let modulus = real.hypot(self.scale * frequency);
        if self.shape == 0.0 {
            let increment = (1.0 + margin) * self.poisson_mean / modulus;
            let atom = -(1.0 - margin) * (self.poisson_mean + 0.5 * self.offset);
            // |expm1(z)| <= |z| exp(|z|). Use the unit moment bound
            // when the increment is too large for this estimate.
            if increment < 0.5 {
                return (atom + increment + increment.ln()).exp();
            }
            return 1.0;
        }
        let initial =
            self.initial * (self.scale * real) * (frequency / modulus).hypot(0.5 / modulus).powi(2);
        let immigration = self.shape * (0.5 * self.elapsed + modulus.ln()).max(0.0);
        (-(1.0 - margin) * (initial + immigration)).exp()
    }
}
