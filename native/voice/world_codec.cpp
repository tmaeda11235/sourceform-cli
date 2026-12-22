#include <world/codec.h>

// WORLD codec for 48 kHz, 5 ms frames with 60 spectral and 5 noise coefficients.
extern "C" __declspec(dllexport) int daw_world_decode_v1(
    const double* const* spectral, const double* const* noise, int frames,
    double** spectrum, double** ap) noexcept {
    try {
        if (GetNumberOfAperiodicities(48000) != 5) return 1;
        DecodeSpectralEnvelope(spectral, frames, 48000, 2048, 60, spectrum);
        DecodeAperiodicity(noise, frames, 48000, 2048, ap);
        return 0;
    } catch (...) {
        return 1;
    }
}
