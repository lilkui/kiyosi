use std::{collections::BTreeMap, error::Error, str::FromStr};

use kiyosi::{
    Date, Greek, GreeksRequest, OptionType, PricingContext, PricingEngine, PricingResult,
    Timestamp, instruments::OptionContract,
};

pub type Price = Box<dyn Fn() -> Result<f64, kiyosi::Error>>;
pub type Failure = Box<dyn Error>;

pub const FD_GREEKS: [Greek; 3] = [Greek::Delta, Greek::Gamma, Greek::Theta];
pub const EUROPEAN_GREEKS: [Greek; 6] = [
    Greek::Delta,
    Greek::Gamma,
    Greek::Theta,
    Greek::Vega,
    Greek::Rho,
    Greek::DividendRho,
];

type GreekValues = (f64, [f64; EUROPEAN_GREEKS.len()]);
type GreekQuote = Box<dyn Fn() -> kiyosi::Result<GreekValues>>;

pub enum Quote {
    Price(Price),
    Greeks(&'static [Greek], GreekQuote),
}

pub fn prepare_price<I: OptionContract + 'static>(
    engine: impl PricingEngine<I> + 'static,
    option: I,
    context: PricingContext,
) -> Price {
    Box::new(move || {
        engine.price(
            std::hint::black_box(&option),
            std::hint::black_box(&context),
        )
    })
}

pub fn prepare_vanilla<I: OptionContract + 'static, E: PricingEngine<I> + 'static>(
    engine: E,
    option: I,
    context: PricingContext,
    greeks: Option<&'static [Greek]>,
    quote_greeks: impl Fn(&E, &I, &PricingContext, GreeksRequest) -> kiyosi::Result<PricingResult>
    + 'static,
) -> Quote {
    if let Some(greeks) = greeks {
        let request = GreeksRequest::new(greeks.iter().copied());
        Quote::Greeks(
            greeks,
            Box::new(move || {
                let result = quote_greeks(
                    &engine,
                    std::hint::black_box(&option),
                    std::hint::black_box(&context),
                    request,
                )?;
                let mut values = [0.0; EUROPEAN_GREEKS.len()];
                for (index, &greek) in greeks.iter().enumerate() {
                    values[index] = result.require(greek)?;
                }
                Ok((result.price(), values))
            }),
        )
    } else {
        Quote::Price(prepare_price(engine, option, context))
    }
}

pub struct Request(BTreeMap<String, String>);

impl Request {
    pub fn parse() -> Result<Self, Failure> {
        let mut values = BTreeMap::new();
        for argument in std::env::args().skip(1) {
            let (key, value) = argument.split_once('=').ok_or("expected key=value")?;
            if values.insert(key.to_owned(), value.to_owned()).is_some() {
                return Err(format!("duplicate parameter: {key}").into());
            }
        }
        Ok(Self(values))
    }

    pub fn take(&mut self, key: &str) -> Result<String, Failure> {
        self.take_optional(key)
            .ok_or_else(|| format!("missing parameter: {key}").into())
    }

    pub fn take_optional(&mut self, key: &str) -> Option<String> {
        self.0.remove(key)
    }

    pub fn number<T: FromStr>(&mut self, key: &str) -> Result<T, Failure>
    where
        T::Err: Error + 'static,
    {
        Ok(self.take(key)?.parse()?)
    }

    pub fn bsm_market(&mut self) -> Result<[f64; 4], Failure> {
        let spot: f64 = self.number("spot")?;
        let rate = self.number("rate")?;
        let dividend = self.number("dividend")?;
        let volatility: f64 = self.number("volatility")?;
        if !spot.is_finite() || spot <= 0.0 || !volatility.is_finite() || volatility <= 0.0 {
            return Err("positive finite spot and volatility required".into());
        }
        Ok([spot, rate, dividend, volatility])
    }

    pub fn bsm_inputs(&mut self) -> Result<[f64; 5], Failure> {
        let [spot, rate, dividend, volatility] = self.bsm_market()?;
        let strike: f64 = self.number("strike")?;
        if !strike.is_finite() || strike <= 0.0 {
            return Err("positive finite strike required".into());
        }
        Ok([spot, strike, rate, dividend, volatility])
    }

    pub fn date(&mut self, key: &str) -> Result<Timestamp, Failure> {
        let value = self.take(key)?;
        let parts: Vec<&str> = value.split('-').collect();
        if parts.len() != 3 || parts[0].len() != 4 || parts[1].len() != 2 || parts[2].len() != 2 {
            return Err(format!("invalid ISO date: {value}").into());
        }
        Ok(Date::new(parts[0].parse()?, parts[1].parse()?, parts[2].parse()?)?.start_of_day())
    }

    pub fn option(&mut self) -> Result<OptionType, Failure> {
        match self.take("option")?.as_str() {
            "call" => Ok(OptionType::Call),
            "put" => Ok(OptionType::Put),
            value => Err(format!("invalid option: {value}").into()),
        }
    }

    pub fn finish(self) -> Result<(), Failure> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(format!("unknown parameters: {:?}", self.0.keys()).into())
        }
    }
}
