#include <wasmtime.hh>
#include <algorithm>
#include <charconv>
#include <optional>
#include <span>
#include <chrono>
#include <condition_variable>
#include <fstream>
#include <iostream>
#include <mutex>
#include <stdexcept>
#include <string>
#include <string_view>
#include <thread>
#include <vector>
#include "../src/utf8.h"

using namespace wasmtime;
using namespace std::chrono;
using std::runtime_error;
using std::string;
using std::string_view;

struct Limits {
    bool io = false;
    std::optional<string> input;
    string args;
    size_t pages = 64;
    size_t time_ms = 100;
    size_t output = 65536;
};

struct Output {
    string lines;
    string errors;
    std::optional<uint8_t> status;
};

struct Run {
    const Limits &limits;
    Output output;
    bool consumed = false;

    Result<int32_t, Trap> call(uint32_t number, string_view request, std::span<char> reply) {
        if (!limits.io) return Trap("host call denied");
        if (number == 1 || number == 2) {
            if (!reply.empty()) return Trap("output requires an empty reply range");
            size_t used = output.lines.size() + output.errors.size();
            if (request.size() >= limits.output - used) return Trap("output limit exceeded");
            auto &stream = number == 1 ? output.lines : output.errors;
            stream.append(request);
            stream.push_back('\n');
            return 0;
        }
        if (number == 5) {
            if (!reply.empty() || request.size() != 1) return Trap("exit requires a one-byte status");
            output.status = static_cast<uint8_t>(request[0]);
            return Trap("program exit");
        }
        if (number != 3 && number != 4) return Trap("host call denied");
        if (!request.empty()) return Trap("input requires an empty request range");
        if (number == 3 && !limits.input) return -2;
        string_view text = number == 4 ? limits.args : *limits.input;
        if (number == 3 && consumed) text = {};
        if (!mg_valid_utf8(text.data(), text.size())) {
            if (number == 3) consumed = true;
            return -1;
        }
        if (!reply.empty()) {
            if (reply.size() != text.size()) return Trap("invalid input reply size");
            std::copy(text.begin(), text.end(), reply.begin());
            if (number == 3) consumed = true;
        }
        return static_cast<int32_t>(text.size());
    }

    Result<int32_t, Trap> dispatch(Caller caller, uint32_t number, uint64_t request, uint64_t reply) {
        auto item = caller.get_export("memory");
        auto memory = item ? std::get_if<Memory>(&*item) : nullptr;
        if (!memory) return Trap("missing memory export");
        auto data = memory->data(caller.context());
        auto valid = [&](uint64_t range) {
            size_t offset = uint32_t(range);
            size_t length = range >> 32;
            return offset <= data.size() && length <= data.size() - offset;
        };
        if (!valid(request)) return Trap("request outside memory");
        if (!valid(reply)) return Trap("reply outside memory");
        if ((number == 3 || number == 4) ? request != 0 : reply != 0) return Trap("unexpected host call range");
        auto base = reinterpret_cast<char *>(data.data());
        return call(number, {base + uint32_t(request), size_t(request >> 32)},
                    {base + uint32_t(reply), size_t(reply >> 32)});
    }

    std::vector<Extern> link(Store &store, const Module &module) {
        bool io = false;
        bool has_memory = false;
        for (auto item : module.exports()) {
            if (item.name() == "memory") {
                auto type = ExternType::from_export(item);
                auto memory = std::get_if<MemoryType::Ref>(&type);
                if (!memory) throw runtime_error("invalid memory export");
                if (memory->min() > limits.pages) throw runtime_error("initial memory limit exceeded");
                has_memory = true;
            }
            if (item.name() != "magic.needs.io") continue;
            auto type = ExternType::from_export(item);
            auto marker = std::get_if<GlobalType::Ref>(&type);
            if (!marker || marker->is_mutable() || marker->content() != ValType::i32())
                throw runtime_error("invalid needs declaration for io");
            io = true;
        }
        std::vector<Extern> imports;
        for (auto item : module.imports()) {
            auto name = item.name();
            bool numbered = item.module() == "magic.v1" && name.size() == 1 && name[0] >= '1' && name[0] <= '5';
            bool legacy = item.module() == "env" && name == "host_log";
            if (!numbered && !legacy) throw runtime_error("unknown import " + string(item.module()) + "." + string(name));
            if (!io) throw runtime_error("import requires main to declare needs { io }");
            if (!limits.io) throw runtime_error("io denied, pass --allow io to grant access");
            if (numbered) {
                if (!has_memory) throw runtime_error("host calls require an exported memory");
                imports.emplace_back(Func::wrap(store, [this, number = name[0] - '0'](Caller caller, int64_t request, int64_t reply) {
                    return dispatch(caller, number, request, reply);
                }));
            } else {
                imports.emplace_back(Func::wrap(store, [this](int64_t n) -> Result<std::monostate, Trap> {
                    auto result = call(1, std::to_string(n), {});
                    if (!result) return result.err();
                    return std::monostate{};
                }));
            }
        }
        return imports;
    }
};

std::vector<uint8_t> read_binary(const char *path) {
    std::ifstream file(path, std::ios::binary | std::ios::ate);
    if (!file) throw runtime_error("could not open module");
    auto size = file.tellg();
    if (size < 0 || size > 4 * 1024 * 1024) throw runtime_error("module exceeds 4 MiB");
    std::vector<uint8_t> bytes(size);
    file.seekg(0);
    if (!file.read(reinterpret_cast<char *>(bytes.data()), size)) throw runtime_error("could not read module");
    return bytes;
}

Output run(Engine &engine, const Limits &limits, const char *path) {
    auto bytes = read_binary(path);
    auto compiled = Module::compile(engine, Span<uint8_t>(bytes.data(), bytes.size()));
    if (!compiled) throw runtime_error(compiled.err().message());
    auto module = compiled.ok();
    Run state{limits, {}};
    Store store(engine);
    store.limiter(limits.pages * 65536, 0, 1, 0, 1);
    auto imports = state.link(store, module);
    store.context().set_epoch_deadline(1);
    auto deadline = steady_clock::now() + milliseconds(limits.time_ms);
    std::jthread timer([&](std::stop_token stop) {
        std::mutex mutex;
        std::unique_lock lock(mutex);
        std::condition_variable_any cv;
        cv.wait_until(lock, stop, deadline, [] { return false; });
        if (!stop.stop_requested()) engine.increment_epoch();
    });
    auto loaded = Instance::create(store, module, imports);
    if (steady_clock::now() >= deadline) throw runtime_error("time limit exceeded");
    if (!loaded) throw runtime_error(loaded.err().message());
    auto instance = loaded.ok();
    auto entry = instance.get(store, "main");
    auto main = entry ? std::get_if<Func>(&*entry) : nullptr;
    if (!main) throw runtime_error("missing main function");
    auto result = main->call(store, {});
    if (steady_clock::now() >= deadline) throw runtime_error("time limit exceeded");
    if (!result && !state.output.status) {
        auto item = instance.get(store, "magic.oom");
        if (auto flag = item ? std::get_if<Global>(&*item) : nullptr) {
            auto value = flag->get(store);
            if (value.kind() == ValKind::I32 && value.i32()) throw runtime_error("memory limit exceeded");
        }
        throw runtime_error(result.err().message());
    }
    return std::move(state.output);
}

size_t number(string_view value, size_t max) {
    size_t n = 0;
    auto end = value.data() + value.size();
    auto parsed = std::from_chars(value.data(), end, n);
    if (parsed.ec != std::errc{} || parsed.ptr != end || !n || n > max)
        throw runtime_error("expected an integer from 1 to " + std::to_string(max));
    return n;
}

int main(int argc, char **argv) try {
    Limits limits;
    int i = 1;
    while (i < argc && string_view(argv[i]).starts_with("--")) {
        string_view flag = argv[i++];
        if (flag == "--stdin") {
            limits.input.emplace();
            continue;
        }
        if (i == argc) throw runtime_error("missing value for " + string(flag));
        string_view value = argv[i++];
        if (flag == "--allow" && value == "io") limits.io = true;
        else if (flag == "--mem-pages") limits.pages = number(value, 16384);
        else if (flag == "--time-ms") limits.time_ms = number(value, 60000);
        else if (flag == "--output-bytes") limits.output = number(value, 16777216);
        else throw runtime_error("unknown option or grant " + string(flag) + " " + string(value));
    }
    int end = i;
    while (end < argc && string_view(argv[end]) != "--") ++end;
    if (i == end) throw runtime_error("expected at least one Wasm file");
    for (int j = end + 1; j < argc; ++j) {
        limits.args.append(argv[j]);
        limits.args.push_back('\0');
        if (limits.args.size() > 16777216) throw runtime_error("arguments exceed 16 MiB");
    }
    if (limits.input) {
        if (!limits.io) throw runtime_error("io denied, --stdin requires --allow io");
        char buf[8192];
        while (std::cin.read(buf, sizeof(buf)) || std::cin.gcount()) {
            limits.input->append(buf, std::cin.gcount());
            if (limits.input->size() > 16777216) throw runtime_error("stdin exceeds 16 MiB");
        }
        if (!std::cin.eof()) throw runtime_error("could not read stdin");
    }
    Config config;
    config.parallel_compilation(false);
    config.epoch_interruption(true);
    config.wasm_multi_memory(false);
    config.wasm_memory64(false);
    config.wasm_threads(false);
    config.memory_reservation(limits.pages * 65536);
    config.memory_guard_size(65536);
    Engine engine(std::move(config));
    int status = 0;
    for (; i < end; i++) {
        try {
            auto out = run(engine, limits, argv[i]);
            std::cout << out.lines;
            std::cerr << out.errors;
            if (status == 0 && out.status) status = *out.status;
        } catch (const std::exception &error) {
            std::cerr << argv[i] << ": " << error.what() << '\n';
            status = 1;
        }
    }
    return status;
} catch (const std::exception &error) {
    std::cerr << error.what() << '\n';
    return 2;
}
