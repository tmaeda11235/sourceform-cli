// Optional Windows research adapter for the ONNX Runtime CPU package.
// All model and tensor storage is owned by the calling Rust thread.
#include <onnxruntime_cxx_api.h>
#include <cstdio>
#include <cstring>

#include <initializer_list>
#include <stdexcept>
#include <vector>

template<class Run>
static int run_ort(const void* model, size_t bytes, char* error, size_t capacity, Run run) noexcept {
    try {
        Ort::Env env(ORT_LOGGING_LEVEL_ERROR, "daw");
        env.DisableTelemetryEvents();
        Ort::SessionOptions options;
        options.SetIntraOpNumThreads(1);
        Ort::Session session(env, model, bytes, options);
        auto cpu = Ort::MemoryInfo::CreateCpu(OrtArenaAllocator, OrtMemTypeDefault);
        run(session, cpu);
        return 0;
    } catch (const std::exception& e) {
        std::snprintf(error, capacity, "%s", e.what());
    } catch (...) {
        std::snprintf(error, capacity, "unknown ORT failure");
    }
    return 1;
}

extern "C" __declspec(dllexport) int daw_probe_v1(
    const void* model, size_t bytes, float* x, int64_t rows, int64_t inputs,
    float* first, float* second, int64_t outputs, char* error, size_t capacity) noexcept {
    return run_ort(model, bytes, error, capacity, [&](Ort::Session& session, const Ort::MemoryInfo& cpu) {
        auto tensor = [&](float* data, int64_t cols) {
            int64_t shape[] = {1, rows, cols};
            return Ort::Value::CreateTensor<float>(cpu, data, rows * cols, shape, 3);
        };
        auto input = tensor(x, inputs);
        Ort::Value values[] = {tensor(first, outputs), Ort::Value(nullptr)};
        if (second) values[1] = tensor(second, outputs);
        const char* source[] = {"x"};
        const char* targets[] = {second ? "mean" : "features", "sigma"};
        session.Run(Ort::RunOptions{nullptr}, source, &input, 1, targets, values, second ? 2 : 1);
    });
}

// Caller provides disjoint buffers matching the packed Canon v1 stage.
// p is the outer padded length. No model-provided operators are registered.
extern "C" __declspec(dllexport) int daw_static_v1(
    const void* model, size_t bytes, int64_t p, int64_t width,
    float* x, float* extra, float* y, char* error, size_t capacity) noexcept {
    return run_ort(model, bytes, error, capacity, [&](Ort::Session& session, const Ort::MemoryInfo& cpu) {
        if (!x || !y || p <= 0 || p % 4 || p > PTRDIFF_MAX / (101 * 60 * sizeof(float)))
            throw std::invalid_argument("expected padded frame count and input/output buffers");
        auto tensor = [&](float* data, std::initializer_list<int64_t> shape) {
            size_t count = 1;
            for (auto n : shape) count *= n;
            return Ort::Value::CreateTensor<float>(cpu, data, count, shape.begin(), shape.size());
        };
        auto run = [&](std::initializer_list<const char*> names, Ort::Value* values,
                       const char* target, Ort::Value output) {
            session.Run(Ort::RunOptions{nullptr}, names.begin(), values, names.size(),
                        &target, &output, 1);
        };
        if (width == 1 && extra) {
            Ort::Value inputs[] = {tensor(x, {p, 282}), tensor(extra, {p / 4 + 1, 1})};
            run({"features", "mask"}, inputs, "lf0", tensor(y, {p, 1}));
        } else if (width == 256 || width == 128 || width == 343) {
            auto input = tensor(x, {1, p, width == 343 ? 343 : 283});
            run({"x"}, &input, "y", tensor(y, {1, p, width == 343 ? 1 : width}));
        } else if ((width == 60 || width == 5) && extra) {
            // extra: initial state, followed by noise for t=99..0 in that order.
            // Alternate the output buffer so step zero always lands in y.
            const auto size = width * p;
            std::vector<float> scratch(size);
            float* state = extra;
            const int64_t one = 1;
            for (int64_t t = 99; t >= 0; --t) {
                float* next = t % 2 ? scratch.data() : y;
                Ort::Value inputs[] = {
                    tensor(state, {1, 1, width, p}),
                    Ort::Value::CreateTensor<int64_t>(cpu, &t, 1, &one, 1),
                    tensor(x, {1, width == 60 ? 256 : 128, p}),
                    tensor(extra + (100 - t) * size, {1, 1, width, p})};
                run({"x", "time", "conditioning", "noise"}, inputs, "y",
                    tensor(next, {1, 1, width, p}));
                state = next;
            }
        } else {
            throw std::invalid_argument("unsupported static stage or missing extra input");
        }
    });
}
