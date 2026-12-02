//! Native pricing-request batches for the optional `QuantLib` comparison suite.

mod american_monte_carlo;
mod asian;
mod barriers;
mod common;
mod crr;
mod digital;
mod european;
mod fd;
mod heston;
mod local_vol;
mod monte_carlo;
mod quadrature;

use std::{hint::black_box, time::Instant};

use common::{EUROPEAN_GREEKS, FD_GREEKS, Quote, Request};

fn measure<T: Default>(
    quote: impl Fn() -> kiyosi::Result<T>,
    iterations: u64,
    warmup_iterations: u32,
) -> kiyosi::Result<(T, u128)> {
    for _ in 0..warmup_iterations {
        black_box(quote()?);
    }
    let mut result = T::default();
    let start = Instant::now();
    for _ in 0..iterations {
        result = black_box(quote()?);
    }
    Ok((result, start.elapsed().as_nanos()))
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::args().len() == 2 && std::env::args().nth(1).as_deref() == Some("--info") {
        println!(
            "{{\"library\":\"kiyosi\",\"version\":\"{}\",\"skip_warmup\":true,\"fd_greeks_single_rollback\":true,\"families\":[\"european_bsm\",\"european_bsm_greeks\",\"digital_bsm\",\"geometric_asian_bsm\",\"arithmetic_asian_bsm\",\"fd_bsm\",\"fd_bsm_greeks\",\"fd_local_vol\",\"single_barrier_bsm\",\"binary_barrier_bsm\",\"touch_bsm\",\"double_barrier_bsm\",\"double_touch_bsm\",\"quadrature_vanilla\",\"quadrature_digital\",\"crr_vanilla\",\"crr_barrier\",\"mc_european_bsm\",\"mc_barrier_bsm\",\"mc_american_bsm\",\"heston_analytic\",\"heston_fd_european\",\"heston_fd_american\"]}}",
            env!("CARGO_PKG_VERSION")
        );
        return Ok(());
    }
    let mut request = Request::parse()?;
    let family = request.take("family")?;
    let iterations: u64 = request.number("iterations")?;
    if iterations == 0 {
        return Err("iterations must be positive".into());
    }
    let warmup_iterations = match request.take_optional("skip_warmup").as_deref() {
        None => 3,
        Some("true") => 0,
        Some(_) => return Err("skip_warmup requires true".into()),
    };
    let quote = match family.as_str() {
        "fd_bsm" => fd::prepare(&mut request, None)?,
        "fd_bsm_greeks" => fd::prepare(&mut request, Some(&FD_GREEKS))?,
        "fd_local_vol" => local_vol::prepare(&mut request)?,
        "european_bsm" => european::prepare(&mut request, None)?,
        "european_bsm_greeks" => european::prepare(&mut request, Some(&EUROPEAN_GREEKS))?,
        family => Quote::Price(match family {
            "mc_american_bsm" => american_monte_carlo::prepare(&mut request)?,
            "mc_european_bsm" => monte_carlo::prepare(&mut request, false)?,
            "mc_barrier_bsm" => monte_carlo::prepare(&mut request, true)?,
            "quadrature_vanilla" => quadrature::prepare(&mut request, false)?,
            "quadrature_digital" => quadrature::prepare(&mut request, true)?,
            "crr_vanilla" => crr::prepare(&mut request, false)?,
            "crr_barrier" => crr::prepare(&mut request, true)?,
            "digital_bsm" => digital::prepare(&mut request)?,
            "geometric_asian_bsm" => asian::prepare(&mut request, false)?,
            "arithmetic_asian_bsm" => asian::prepare(&mut request, true)?,
            "single_barrier_bsm" | "binary_barrier_bsm" | "touch_bsm" | "double_barrier_bsm"
            | "double_touch_bsm" => barriers::prepare(&mut request, family)?,
            "heston_analytic" | "heston_fd_european" | "heston_fd_american" => {
                heston::prepare(&mut request, family)?
            }
            _ => return Err(format!("unknown family: {family}").into()),
        }),
    };
    request.finish()?;
    let (price, elapsed, greek_json) = match quote {
        Quote::Price(quote) => {
            let (price, elapsed) = measure(|| black_box(&quote)(), iterations, warmup_iterations)?;
            (price, elapsed, String::new())
        }
        Quote::Greeks(greeks, quote) => {
            let ((price, values), elapsed) =
                measure(|| black_box(&quote)(), iterations, warmup_iterations)?;
            let fields = greeks
                .iter()
                .zip(values)
                .map(|(greek, value)| {
                    if !value.is_finite() {
                        return Err(format!("nonfinite native {}", greek.name()));
                    }
                    Ok(format!("\"{}\":{value:e}", greek.name()))
                })
                .collect::<Result<Vec<_>, _>>()?;
            (
                price,
                elapsed,
                format!(",\"greeks\":{{{}}}", fields.join(",")),
            )
        }
    };
    if !price.is_finite() {
        return Err("nonfinite native price".into());
    }
    println!(
        "{{\"price\":{price:e},\"elapsed_ns\":{elapsed},\"iterations\":{iterations},\"warmup_iterations\":{warmup_iterations}{greek_json}}}"
    );
    Ok(())
}

fn main() {
    if let Err(error) = run() {
        eprintln!("kiyosi benchmark: {error}");
        std::process::exit(1);
    }
}
