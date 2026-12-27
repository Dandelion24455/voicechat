# RNNoise in Puff

Source: [Xiph RNNoise v0.1.1](https://github.com/xiph/rnnoise/tree/v0.1.1) ([archive](https://codeload.github.com/xiph/rnnoise/tar.gz/refs/tags/v0.1.1), SHA-256 `1641712c9ae31f3b364e8b2f2e0ec3ce24330e76055c151f695941b0ea5d3987`). See COPYING for the upstream license. The Windows package includes it as licenses/RNNoise.txt.

Only inference sources, headers and the bundled original weights (src/rnn_data.c) are used. No extra model download or custom model reader is required. The private build does not expose the file-loading API from the upstream header.

Local changes for this pinned version

- common.h, pitch.c and celt_lpc.c use stack allocation for bounded variable-length scratch arrays on MSVC.
- denoise.c exposes a one-time table initialization hook for Rust OnceLock and checks state allocation failures.
- kiss_fft.c checks twiddle allocation and initializes fields used in cleanup.
- build.rs compiles these sources into a static archive. Keep the 480-sample frame check and signed 16-bit float scaling in src/denoise.rs in sync with the upstream demo when upgrading.
