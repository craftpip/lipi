# Third-party notices

Lipi is a changed version of [Handy](https://github.com/cjpais/Handy), Copyright (c) 2025 CJ Pais, under the MIT License ([LICENSE](LICENSE)).

It also contains:

| What                                                       | From                                                                                                                                                 | License                   |
| ---------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------- |
| The sounds `tick_start.wav` and `tick_stop.wav`, unchanged | [ThumbFree](https://github.com/kabrapratik28/ThumbFree), Copyright 2026 Pratik Kabara                                                                | Apache License 2.0        |
| Speech engine                                              | [transcribe.cpp](https://github.com/handy-computer/transcribe.cpp) and [ggml](https://github.com/ggml-org/ggml)                                      | MIT                       |
| Voice detection model                                      | [Silero VAD](https://github.com/snakers4/silero-vad)                                                                                                 | MIT                       |
| Fonts Gabarito and Figtree                                 | [Gabarito](https://github.com/naipefoundry/gabarito), [Figtree](https://github.com/erikdkennedy/figtree), Copyright 2022 The Figtree Project Authors | SIL Open Font License 1.1 |
| A subset of Noto Sans CJK, for language names              | [Noto CJK](https://github.com/notofonts/noto-cjk), Copyright Adobe                                                                                   | SIL Open Font License 1.1 |
| App framework                                              | [Tauri](https://tauri.app)                                                                                                                           | MIT or Apache License 2.0 |

The full texts are in [`src-tauri/resources/licenses/`](src-tauri/resources/licenses/), and are installed with the app. The Rust and JavaScript libraries are listed with their versions in `src-tauri/Cargo.lock` and `bun.lock`. Speech models are downloaded separately, under the licenses their makers chose.
