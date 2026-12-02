#include "european.hpp"
#include "quadrature.hpp"
#include "crr.hpp"
#include "digital.hpp"
#include "asian.hpp"
#include "fd.hpp"
#include "local_vol.hpp"
#include "barriers.hpp"
#include "monte_carlo.hpp"
#include "american_monte_carlo.hpp"
#include "heston.hpp"
#include <array>
#include <atomic>
#include <chrono>
#include <cstdint>
#include <iomanip>
#include <iostream>
#include <limits>

namespace {
struct Greek {
    const char* name;
    double (QuantLib::OneAssetOption::*get)() const;
};
constexpr std::array<Greek, 6> greeks{{
    {"delta", &QuantLib::OneAssetOption::delta},
    {"gamma", &QuantLib::OneAssetOption::gamma},
    {"theta", &QuantLib::OneAssetOption::theta},
    {"vega", &QuantLib::OneAssetOption::vega},
    {"rho", &QuantLib::OneAssetOption::rho},
    {"dividend_rho", &QuantLib::OneAssetOption::dividendRho},
}};

void greek_batch(const bench::AssetOption& option, std::size_t count,
                 std::uint64_t iterations, int warmup_iterations) {
    volatile double price = 0;
    volatile double values[greeks.size()]{};
    const auto quote = [&]() {
        option->recalculate();
        price = option->NPV();
        for (std::size_t i = 0; i < count; ++i)
            values[i] = ((*option).*greeks[i].get)();
    };
    for (int i = 0; i < warmup_iterations; ++i) quote();
    const auto start = std::chrono::steady_clock::now();
    for (std::uint64_t i = 0; i < iterations; ++i) {
        std::atomic_signal_fence(std::memory_order_seq_cst);
        quote();
    }
    const auto elapsed = std::chrono::duration_cast<std::chrono::nanoseconds>(std::chrono::steady_clock::now() - start).count();
    if (!std::isfinite(price)) throw std::runtime_error("nonfinite native price");
    for (std::size_t i = 0; i < count; ++i)
        if (!std::isfinite(values[i])) throw std::runtime_error(std::string("nonfinite native ") + greeks[i].name);
    std::cout << std::setprecision(17) << "{\"price\":" << price << ",\"elapsed_ns\":" << elapsed
              << ",\"iterations\":" << iterations << ",\"warmup_iterations\":" << warmup_iterations << ",\"greeks\":{";
    for (std::size_t i = 0; i < count; ++i)
        std::cout << (i ? ",\"" : "\"") << greeks[i].name << "\":" << values[i];
    std::cout << "}}\n";
}
}

int main(int argc, char** argv) {
    try {
        if (argc == 2 && std::string(argv[1]) == "--info") {
            std::cout << "{\"library\":\"QuantLib\",\"version\":\"" << QL_VERSION
                      << "\",\"runtime_version\":\"unavailable: QuantLib exposes no runtime version API"
                      << "\",\"skip_warmup\":true,\"families\":[\"european_bsm\",\"european_bsm_greeks\",\"digital_bsm\",\"geometric_asian_bsm\",\"arithmetic_asian_bsm\",\"fd_bsm\",\"fd_bsm_greeks\",\"fd_local_vol\",\"single_barrier_bsm\",\"binary_barrier_bsm\",\"touch_bsm\",\"double_barrier_bsm\",\"double_touch_bsm\",\"quadrature_vanilla\",\"quadrature_digital\",\"crr_vanilla\",\"crr_barrier\",\"mc_european_bsm\",\"mc_barrier_bsm\",\"mc_american_bsm\",\"heston_analytic\",\"heston_fd_european\",\"heston_fd_american\"]}\n";
            return 0;
        }
        bench::Request request(argc, argv);
        const auto family = request.take("family");
        const auto count = request.take("iterations");
        std::size_t end;
        if (count.empty() || count.front() == '-') throw std::runtime_error("iterations must be positive");
        const auto iterations = std::stoull(count, &end);
        if (end != count.size() || iterations == 0) throw std::runtime_error("iterations must be positive integer");
        int warmup_iterations = 3;
        if (request.values.count("skip_warmup")) {
            if (request.take("skip_warmup") != "true") throw std::runtime_error("skip_warmup requires true");
            warmup_iterations = 0;
        }
        if (family == "european_bsm_greeks" || family == "fd_bsm_greeks") {
            const bool analytic = family == "european_bsm_greeks";
            auto option = analytic ? bench::european(request) : bench::fd(request, true);
            request.finish();
            greek_batch(option, analytic ? greeks.size() : 3, iterations, warmup_iterations);
            return 0;
        }
        bench::Price price;
        if (family == "mc_american_bsm") price = bench::american_monte_carlo(request);
        else if (family == "mc_european_bsm") price = bench::monte_carlo(request, false);
        else if (family == "mc_barrier_bsm") price = bench::monte_carlo(request, true);
        else if (family == "fd_bsm") price = bench::option_price(bench::fd(request));
        else if (family == "fd_local_vol") price = bench::local_vol(request);
        else if (family == "european_bsm") price = bench::option_price(bench::european(request));
        else if (family == "quadrature_vanilla") price = bench::quadrature(request, false);
        else if (family == "quadrature_digital") price = bench::quadrature(request, true);
        else if (family == "crr_vanilla") price = bench::crr(request, false);
        else if (family == "crr_barrier") price = bench::crr(request, true);
        else if (family == "digital_bsm") price = bench::digital(request);
        else if (family == "geometric_asian_bsm") price = bench::asian(request, false);
        else if (family == "arithmetic_asian_bsm") price = bench::asian(request, true);
        else if (family == "single_barrier_bsm" || family == "binary_barrier_bsm" || family == "touch_bsm" || family == "double_barrier_bsm" || family == "double_touch_bsm") price = bench::barriers(request, family);
        else if (family == "heston_analytic" || family == "heston_fd_european" || family == "heston_fd_american") price = bench::heston(request, family);
        else throw std::runtime_error("unknown family: " + family);
        request.finish();
        volatile double result = 0;
        for (int i = 0; i < warmup_iterations; ++i) result = price();
        const auto start = std::chrono::steady_clock::now();
        for (std::uint64_t i = 0; i < iterations; ++i) {
            std::atomic_signal_fence(std::memory_order_seq_cst);
            result = price();
        }
        const auto elapsed = std::chrono::duration_cast<std::chrono::nanoseconds>(std::chrono::steady_clock::now() - start).count();
        if (!std::isfinite(result)) throw std::runtime_error("nonfinite native price");
        std::cout << std::setprecision(17) << "{\"price\":" << result << ",\"elapsed_ns\":" << elapsed
                  << ",\"iterations\":" << iterations << ",\"warmup_iterations\":" << warmup_iterations << "}\n";
    } catch (const std::exception& error) {
        std::cerr << "QuantLib benchmark: " << error.what() << '\n';
        return 1;
    }
}
