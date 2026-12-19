# Contributing to IronSandbox

Thank you for helping improve **IronSandbox** (an unofficial, offline single-player sandbox and AI fork based on [VERA20K](https://github.com/YuriPlanet/vera20k), licensed under GPLv3). Before opening a pull request or issue, please read the terms below alongside [LEGAL.md](LEGAL.md).

## License terms for contributions

By submitting a pull request, you agree that:

- **Code, documentation, translations, scripts, and data:** Your original contributions — and any material for which you are authorized by the copyright holders to grant these terms — are licensed under the [GPLv3](LICENSE-GPL) together with the [Section 7 additional terms](LEGAL.md#additional-terms) preserved from upstream in [LEGAL.md](LEGAL.md) (prohibiting misrepresentation of origin, requiring modified versions to be marked as changed and not presented as official VERA20K, and granting no upstream trademark rights).
- **Ported or third-party open-source material:** Any third-party or ported open-source material included in your submission (such as code derived from VERA20K, Phobos, Kratos, Ares, or FFmpeg) remains under its own compatible license, with all required copyright, license, and attribution notices preserved.
- **No third-party branding or retail assets:** IronSandbox uses its own icon and branding and is not affiliated with Electronic Arts Inc., YuriPlanet / VERA20K, or any third-party mod team. Pull requests must not add third-party trademarks, logos, or copyrighted game assets.
- **Copyright and credit:** You retain copyright in your own contributions and keep full credit for your work.

## Origin and cleanliness requirements

By submitting a pull request, you certify that:

1. Your submission is your own original work, or third-party material whose license is compatible with GPLv3 and whose required copyright, license, and attribution notices are preserved in full.
2. You have the right to submit the contribution on the terms above.
3. Your submission does **not** include retail Red Alert 2 / Yuri's Revenge executables, retail game assets, or unauthorized proprietary third-party code.
4. Your submission does **not** include third-party mod unit IDs, names, or hardcoded mod-specific gameplay branches in public engine source or tests (engine logic should remain generic and rule-attribute driven; read-only directory detection solely for non-affiliation notices is exempted).
5. Any tool-assisted changes you submit were directed, reviewed, and verified by you before opening the pull request.

## Trademarks and project boundaries

- IronSandbox is an independent unofficial fork; contributing grants no rights to use official VERA20K, EA, or third-party mod names or logos.
- Please report IronSandbox bugs at [IronSandbox Issues](https://github.com/Yanami-manba/iron-sandbox/issues) rather than upstream VERA20K or third-party mod communities.

## Development workflow

- Start a `feature/<topic>` or `fix/<topic>` branch from `main` and target `main` in your pull request.
- Keep `src/sim/` deterministic (no host-dependent `f32`/`f64` trig/sqrt, wall-clock, or `HashMap` iteration-order dependence) and pass `vera20k-arch-guards`.
- Run focused Rust/Python tests covering your change and include validation notes in the pull request description.
