# SpeexDSP echo canceller

Source [SpeexDSP 1.2.1](https://downloads.xiph.org/releases/speex/speexdsp-1.2.1.tar.gz), SHA-256 `8c777343e4a6399569c72abc38a95b24db56882c83dbdb6c6424a5f4aeb54d3d`.

Puff builds the floating-point MDF echo canceller and SmallFT statically. src contains the required subset of libspeexdsp. The generated integer type header uses stdint.h. Trailing whitespace in os_support.h was normalized. See COPYING and the individual source notices. The Windows package includes licenses/SpeexDSP.txt.
