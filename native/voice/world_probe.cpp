#include <world/synthesis.h>

// Windows x64 adapter for the fixed Yoko WORLD synthesis configuration.
extern "C" __declspec(dllexport) int daw_world_v1(
    const double* hz, int frames, const double* const* spectrum,
    const double* const* ap, double* samples) noexcept {
    try {
        Synthesis(hz, frames, spectrum, ap, 2048, 5.0, 48000, frames * 240, samples);
        return 0;
    } catch (...) {
        return 1;
    }
}
