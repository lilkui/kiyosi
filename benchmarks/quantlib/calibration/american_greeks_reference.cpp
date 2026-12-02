// Offline exercise-boundary and independent FD reference probes.
#include "../common.hpp"
#include <iomanip>
#include <iostream>

int main(int argc, char** argv) {
    using namespace QuantLib;
    try {
        bench::Request request(argc, argv);
        const auto option_type = request.option();
        const auto valuation = request.date("valuation"), expiry = request.date("expiry");
        const auto spot = request.number("spot"), strike = request.number("strike");
        const auto r = request.number("rate"), q = request.number("dividend");
        const auto vol = request.number("volatility");
        request.finish();
        if (expiry - valuation <= 8 || spot <= 0.4 || strike <= 0 || vol <= 0)
            throw std::runtime_error("invalid American Greek reference inputs");
        const auto payoff = ext::make_shared<PlainVanillaPayoff>(option_type, strike);
        const auto exercise = ext::make_shared<AmericanExercise>(valuation, expiry);
        const auto boundary_price = [&](const ext::shared_ptr<QdFpIterationScheme>& scheme,
                                        double s, Date date) {
            auto process = bench::flat_bsm_process(date, s, r, q, vol);
            VanillaOption option(payoff, exercise);
            option.setPricingEngine(ext::make_shared<QdFpAmericanEngine>(process, scheme));
            return option.NPV();
        };
        std::cout << std::setprecision(17);
        for (const std::string scheme_name : {"accurate", "high_precision"}) {
            const auto scheme = scheme_name == "accurate"
                ? QdFpAmericanEngine::accurateScheme() : QdFpAmericanEngine::highPrecisionScheme();
            const auto base = boundary_price(scheme, spot, valuation);
            for (const int days : {4, 2, 1}) {
                const auto h = 0.1 * days;
                const auto down = boundary_price(scheme, spot - h, valuation);
                const auto up = boundary_price(scheme, spot + h, valuation);
                const auto later = boundary_price(scheme, spot, valuation + days);
                const auto latest = boundary_price(scheme, spot, valuation + 2 * days);
                std::cout << "{\"scheme\":\"" << scheme_name << "\",\"spot_step\":" << h
                          << ",\"days\":" << days << ",\"price\":" << base
                          << ",\"delta\":" << (up - down) / (2 * h)
                          << ",\"gamma\":" << ((up - base) + (down - base)) / (h * h)
                          << ",\"theta\":" << (4 * (later - base) - (latest - base)) * 365 / (2 * days)
                          << "}\n";
            }
        }
        auto process = bench::flat_bsm_process(valuation, spot, r, q, vol);
        for (const auto grid : {std::pair<Size, Size>{1600, 3200}, {3200, 3200}, {1600, 6400}, {3200, 6400}}) {
            const auto [space, time] = grid;
            VanillaOption option(payoff, exercise);
            option.setPricingEngine(ext::make_shared<FdBlackScholesVanillaEngine>(
                process, time, space, 2, FdmSchemeDesc::CrankNicolson()));
            const auto value = option.NPV();
            if (value <= (*payoff)(spot))
                throw std::runtime_error("American Greek reference requires a continuation point");
            const auto delta = option.delta(), gamma = option.gamma();
            // The continuation PDE gives instantaneous theta at the same valuation point.
            const auto theta = r * value - (r - q) * spot * delta - 0.5 * vol * vol * spot * spot * gamma;
            std::cout << "{\"space\":" << space << ",\"time\":" << time
                      << ",\"price\":" << value << ",\"delta\":" << delta
                      << ",\"gamma\":" << gamma << ",\"theta\":" << theta << "}\n";
        }
    } catch (const std::exception& error) {
        std::cerr << "American Greek reference: " << error.what() << '\n';
        return 1;
    }
}
