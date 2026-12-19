# Third-party components

| Component | Role | License |
|---|---|---|
| [DeepFilterNet](https://github.com/Rikorose/DeepFilterNet) (`libDF` library, runs DeepFilterNet models added from the catalog) | Noise reduction | MIT / Apache-2.0 |
| [nnnoiseless](https://github.com/jneem/nnnoiseless) (Rust port of Xiph's RNNoise, with its model) | Default noise reduction engine | BSD-3-Clause |
| [tract](https://github.com/sonos/tract) | Model inference on the CPU | MIT / Apache-2.0 |
| [Slint](https://slint.dev) | User interface | Slint Royalty-free License 2.0 ("Made with Slint" attribution) |
| [windows-rs](https://github.com/microsoft/windows-rs) | Windows API | MIT / Apache-2.0 |
| [tray-icon](https://github.com/tauri-apps/tray-icon) | Notification area icon | MIT / Apache-2.0 |
| [serde](https://serde.rs), serde_json | Settings | MIT / Apache-2.0 |
| [Atkinson Hyperlegible Next](https://github.com/googlefonts/atkinson-hyperlegible-next) (Regular, Bold) | Embedded UI font | SIL Open Font License 1.1 (`crates/app/ui/fonts/OFL-AtkinsonHyperlegibleNext.txt`) |
| [Atkinson Hyperlegible Mono](https://github.com/googlefonts/atkinson-hyperlegible-next-mono) (Regular, Medium) | Embedded mono font | SIL Open Font License 1.1 (`crates/app/ui/fonts/OFL-AtkinsonHyperlegibleMono.txt`) |
| [Archivo](https://github.com/Omnibus-Type/Archivo) (Condensed ExtraBold, SemiCondensed Bold) | Embedded display font (state, titles, badge) | SIL Open Font License 1.1 (`crates/app/ui/fonts/OFL-Archivo.txt`) |

Models in the Engines catalog are downloaded on request from their authors' repositories, not
bundled: DeepFilterNet 3 and DeepFilterNet 3 low latency (MIT / Apache-2.0) and the RNNoise models of
[rnnoise-models](https://github.com/GregorR/rnnoise-models) (not subject to copyright).

MicGarde uses Slint under its royalty-free license for desktop applications, which requires
a visible attribution: it appears in the window footer and in the README.
