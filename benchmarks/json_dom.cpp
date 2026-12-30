#include "simdjson.h"
#include "yyjson.h"

#include <algorithm>
#include <array>
#include <chrono>
#include <cstdint>
#include <fstream>
#include <iomanip>
#include <iostream>
#include <iterator>
#include <memory>
#include <stdexcept>
#include <string>
#include <vector>

using Clock = std::chrono::steady_clock;

extern "C" std::uint8_t ulp_benchmark_simd_backend();
extern "C" bool ulp_benchmark_parse_json(
    const char *input, std::size_t length, bool prefer_avx2, bool indexed);

template <bool PreferAvx2, bool Indexed = false>
bool parse_ulp(const simdjson::padded_string &input) {
    return ulp_benchmark_parse_json(input.data(), input.size(), PreferAvx2, Indexed);
}

bool parse_simdjson(const simdjson::padded_string &input) {
    simdjson::dom::parser parser;
    return !parser.parse(input).error();
}

bool parse_yyjson(const simdjson::padded_string &input) {
    const auto document = yyjson_read(input.data(), input.size(), YYJSON_READ_NOFLAG);
    const bool success = document != nullptr;
    yyjson_doc_free(document);
    return success;
}

void verify_adapters() {
    const simdjson::padded_string valid(std::string_view(R"({"value":[42,"\uD83D\uDE80"]})"));
    simdjson::dom::parser parser;
    int64_t simd_value{};
    if (parser.parse(valid)["value"].at(0).get(simd_value) || simd_value != 42) {
        throw std::runtime_error("simdjson: valid document failed");
    }
    const std::unique_ptr<yyjson_doc, decltype(&yyjson_doc_free)> document(
        yyjson_read(valid.data(), valid.size(), YYJSON_READ_NOFLAG), &yyjson_doc_free);
    if (!document ||
        yyjson_get_int(yyjson_arr_get(yyjson_obj_get(yyjson_doc_get_root(document.get()), "value"), 0)) != 42 ||
        !parse_ulp<false>(valid) || !parse_ulp<true>(valid) ||
        !parse_ulp<false, true>(valid) || !parse_ulp<true, true>(valid)) {
        throw std::runtime_error("yyjson or ULP: valid document failed");
    }
    for (const std::string_view invalid : {"[1,]", "{} {}", "\"\\x\"", "\"\xc0\xaf\""}) {
        const simdjson::padded_string bytes(invalid);
        if (parse_simdjson(bytes) || parse_yyjson(bytes) ||
            parse_ulp<false>(bytes) || parse_ulp<true>(bytes) ||
            parse_ulp<false, true>(bytes) || parse_ulp<true, true>(bytes)) {
            throw std::runtime_error("an adapter accepted invalid JSON");
        }
    }
}

struct Measurement {
    double median_ns;
    double p95_ns;
};

template <typename Parse>
Measurement measure(Parse parse, const simdjson::padded_string &input, int samples, int target_ms) {
    if (!parse(input)) {
        throw std::runtime_error("benchmark document rejected");
    }

    const auto run_batch = [&](std::size_t count) {
        const auto start = Clock::now();
        std::size_t successes = 0;
        for (std::size_t index = 0; index < count; ++index) {
            successes += parse(input);
        }
        const auto end = Clock::now();
        if (successes != count) {
            throw std::runtime_error("parse failed in measured batch");
        }
        return std::chrono::duration<double, std::nano>(end - start).count();
    };

    const double target_ns = target_ms * 1e6;
    std::size_t iterations = 1;
    while (run_batch(iterations) < target_ns) {
        iterations *= 2;
    }

    std::vector<double> durations;
    durations.reserve(samples);
    for (int index = 0; index < samples; ++index) {
        durations.push_back(run_batch(iterations) / iterations);
    }
    std::sort(durations.begin(), durations.end());
    const double median = (durations[(samples - 1) / 2] + durations[samples / 2]) / 2.0;
    const auto p95_index = (95 * samples + 99) / 100 - 1;
    return {median, durations[p95_index]};
}

void report(const char *name, const std::string &implementation, std::size_t bytes, Measurement result) {
    const double mib_per_second = bytes * 1e9 / (result.median_ns * 1024 * 1024);
    std::cout << name << ',' << implementation << ',' << bytes << ',' << std::fixed
              << std::setprecision(2) << result.median_ns << ',' << result.p95_ns
              << ',' << mib_per_second << '\n';
}

int main(int argc, char **argv) {
    try {
        verify_adapters();
        if (argc == 2 && std::string_view(argv[1]) == "--check") {
            return 0;
        }
        if (argc != 5) {
            throw std::runtime_error("usage: json_dom FILE SAMPLES TARGET_MS FIRST_PARSER");
        }
        const int samples = std::stoi(argv[2]);
        const int target_ms = std::stoi(argv[3]);
        const std::string_view first_parser(argv[4]);
        if (samples < 1 || samples > 1000 || target_ms < 1 || target_ms > 1000) {
            throw std::runtime_error("invalid benchmark configuration");
        }
        std::ifstream source(argv[1], std::ios::binary);
        if (!source) {
            throw std::runtime_error("cannot open benchmark document");
        }
        const std::string bytes((std::istreambuf_iterator<char>(source)), {});
        const simdjson::padded_string input(bytes);
        struct Adapter {
            const char *id;
            const char *name;
            std::string implementation;
            bool (*parse)(const simdjson::padded_string &);
        };
        const auto backend = ulp_benchmark_simd_backend();
        const std::string simd = backend == 1 ? "avx2" : backend == 2 ? "neon" : "scalar-fallback";
        std::array<Adapter, 6> adapters{{
            {"simdjson", "simdjson", simdjson::get_active_implementation()->name(), parse_simdjson},
            {"yyjson", "yyjson", "default", parse_yyjson},
            {"ulp-scalar", "ulp-json", "scalar", parse_ulp<false>},
            {"ulp-simd", "ulp-json", simd, parse_ulp<true>},
            {"ulp-index-scalar", "ulp-json", "index-scalar", parse_ulp<false, true>},
            {"ulp-index-simd", "ulp-json", "index-" + simd, parse_ulp<true, true>},
        }};
        const auto first = std::find_if(adapters.begin(), adapters.end(), [&](const Adapter &adapter) {
            return adapter.id == first_parser;
        });
        if (first == adapters.end()) {
            throw std::runtime_error("unknown first parser");
        }
        std::rotate(adapters.begin(), first, adapters.end());
        for (const auto &adapter : adapters) {
            report(adapter.name, adapter.implementation, input.size(),
                   measure(adapter.parse, input, samples, target_ms));
        }
    } catch (const std::exception &error) {
        std::cerr << error.what() << '\n';
        return 1;
    }
}
