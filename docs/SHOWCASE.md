# Showcase

## Web Applications using `h5i-app`

- [o1s](https://github.com/nocompiler-dev/o1s): Patch-based version control for concurrent AI agents, deployable on Cloudflare Workers.
- [o5s](https://github.com/nocompiler-dev/o5s): The universal repository for any kind of data, compatible with Git, OCI, Hugging Face, npm, PyPI, and Maven.
- [senv](https://github.com/nocompiler-dev/senv): Build and serve Lean 4-verified [OpenEnv](https://github.com/openenv/OpenEnv) reinforcement learning environments.
- [h5i-ai-gateway](https://github.com/nocompiler-dev/h5i-ai-gateway): [litellm](https://github.com/BerriAI/litellm) rebuilt in Rust with `h5i-app`, deployable on Vercel.
- [h5i-pay](https://github.com/nocompiler-dev/h5i-pay): Payments, a double-entry ledger and PSP reconciliation on `h5i-app`, deployable on AWS.
- [h5i-db](https://github.com/Koukyosyumei/h5i-db): High-performance time-series database and backtesting engine with an `h5i-app`-based web interface.
- [ai-town](https://github.com/nocompiler-dev/ai-town-rust): [AI Town](https://github.com/a16z-infra/ai-town) rebuilt in Rust with h5i-app
- [Hirameki Maze](https://kininarunote34.com/games/play/maze/): A box-pushing maze puzzle whose generated levels are formally checked to be solvable.

## Benchmarks

- [h5i-app-bench](https://github.com/nocompiler-dev/h5i-app-bench): Benchmarks for formal verification coverage and web application performance across languages.
- [h5i-websec-bench](https://github.com/nocompiler-dev/h5i-websec-bench): AI-driven penetration testing benchmarks using public CTF challenges.
- [FirmwareGym](https://gym.h5i.dev/): Benchmarks AI agents building high-performance Rust firmware with Lean 4 proofs, with CPU and memory use measured in Renode.
- [h5i-app-h1 Rust vs Lean](https://gist.github.com/agourakis82/ea5e9fb36dc2a7f4e63c80ad7bec0c50): A translation-fidelity study that runs the `h5i-app-h1` HTTP/1 parser against its extracted Lean code on 26,380 paired inputs, with no mismatches observed.

## CLI Version Managers

- [aqua-registry](https://github.com/aquaproj/aqua-registry): The standard registry for [aqua](https://aquaproj.github.io/), the declarative CLI version manager. Install h5i with `aqua g -i nocompiler-dev/h5i`.
- [x-cmd](https://www.x-cmd.com/install/h5i): A cross-platform toolbox for the shell whose install module packages h5i. Install it with `x install h5i`.

## Third-Party Tools

- [h5i-fastapi-starter](https://github.com/SumedhAnupSupe/h5i-fastapi-starter): A small FastAPI application with a simple HTML UI, designed to run inside an h5i box.
- [h5i-egress-advisor](https://github.com/AniketR10/h5i-egress-advisor): Turns the egress a box refused into `h5i box allow` lines to review.
- [h5i-git-hooks](https://github.com/VedantMadane/h5i-git-hooks): Git hooks that run your test suite inside an h5i box (pre-commit on the staged tree, pre-push on the tip).
- [h5i-audit-report](https://github.com/Pewpenguin/h5i-audit-report): Turns `h5i browser audit --json` into a self-contained HTML report for archiving and sharing.
- [leangage](https://github.com/conao3/lean-leangage): Web services whose core is one pure function proved in Lean 4 and generated to Rust, Python, and Go, following the `h5i-app` design.

## Selected vulnerabilities found by h5i

- [rustical GHSA-9cp5-7crm-9cf7](https://github.com/lennart-k/rustical/security/advisories/GHSA-9cp5-7crm-9cf7): Missing authorization checks allowed cross-user object deletion.
- [rustfs GHSA-9wgh-5r68-49p7](https://github.com/rustfs/rustfs/security/advisories/GHSA-9wgh-5r68-49p7): A Policy Evaluation That Could Loop Forever
- [Exograph #2320](https://github.com/exograph/exograph/issues/2320): Access-control bypass when protected fields were omitted during record creation.
- [OxiCloud #796](https://github.com/AtalayaLabs/OxiCloud/pull/796): IDOR vulnerability exposing other users' file metadata through music playlists.
