# h5i pitch deck

The seven-slide deck follows the docs' visual system: Archivo display type,
IBM Plex Mono labels, warm monochrome surfaces, square cells, hairline rules
and red accents. `index.html` is the content source; `deck.css` and `deck.js`
provide presentation, mobile reading, keyboard navigation and print layouts.
Without JavaScript, every slide remains readable in order.

The deck tells one story: h5i is a Rust framework for proving that the
critical properties of software are correct, across servers, embedded
devices, and GPUs. Two layers: as open source, h5i is a general formal
verification platform; as a company, firmware is the initial commercial
market. Seven slides: product,
problem, solution, use cases, traction, business model, team
and ask. Do not frame
formal verification as bug finding; it guarantees properties. The solution
slide shows the framework's architecture, not a translation step: the Rust
app kernel with the Lean 4 proof under it, fanning out to three targets, each
named by what it is for, not by its implementation: servers (web
applications, backends), embedded devices (robots, sensors) and GPUs
(high-performance computation). Axum, no_std and Rust-CUDA mean nothing to
an investor. A Rust-to-Lean picture reads as Aeneas. Rust-to-Lean translation itself is Aeneas,
not h5i's invention, so never claim it as unique. Red-teaming and market sizing
stay out; proof and code-size figures appear only on slide 4. The YC guide
is not a checklist. One idea per slide, **20 to 30 words at most** (title and
body; eyebrow and folio excluded). Say "formally verify", not
"mathematically verify". No clipped "A. B." slogans and no noun phrases joined by a comma. The landing page does not link here on purpose.

The use-cases slide (4, "From Web Applications to Bare-Metal Firmware.")
splits the jobs with slide 3: slide 3 explains the shared technology, slide 4
shows concrete uses. Four bullets in two groups, each with a small line icon
(a server rack for web applications, the robot for firmware): payment APIs
formally guaranteed never to send money to the wrong account, SaaS backends
guaranteed never to leak data across tenants, sensors guaranteed to handle
every malformed request safely, robots whose commands are guaranteed to stay
within safe limits. Each names a property, never blanket correctness. These
are intended uses, not customers. The folio carries the evidence: 6
real-world OSS apps ported (40,000+ lines, 1,000+ properties proved; figures
from the founder's progress update of November 30, 2026, not from this
repository, so keep their source on hand) and the firmware demos. Those follow
`examples/embedded/README.md`: the thermostat runs on an STM32F407 emulated
in Renode, and firmware exists for the Seeed XIAO RP2040. Do not say it ran
on hardware unless that README does. NoCompiler and FirmwareGym stay off
this slide.

The cover lists three use cases under the lead: trustworthy web apps in finance,
secure multi-tenant SaaS and reliable robot controllers. Do not write
"bug-free": proofs cover stated properties, not every bug. They are intended uses backed by
examples (`examples/app`, the tenant-scoped apps, `examples/embedded`),
not customers.

The cover shows stars (1,030+), forks (80+) and CLI downloads (4,900+) in a
right-hand column. The traction slide ("Growing Developer Adoption.")
embeds the live star-history.com chart (dark theme), so the PDF render needs
network access to include it. Beside it, four figures: 1,030+ stars, 4,900+
CLI downloads, 14 Early Builder Program signups (the /showcase/ form) and 9
third-party apps and tools on /showcase/, then one line: 80+ forks, 20+
contributors, available through x-cmd and aqua. Stars and downloads were read
from GitHub on November 30, 2026 (1,037 stars, 84 forks, 4,947 release
downloads with Python wheels excluded, via `scripts/h5i-stat.sh`). The OS
donut was dropped: investors care about who builds with h5i, not the Linux
share. Do not say "active": only about ten committed in the last 90 days.
The business model slide ("Commercial Verification Infrastructure.") sells verification infrastructure on top of the
open-source framework. Free today: the Rust application framework, Lean 4
formal verification, local development tools and integrated security
testing. Paid (planned): continuous verification, team collaboration and
audit reports, enterprise integration and support. Verified binary
optimization stays off until it exists. Under both sits the
initial commercial focus: embedded systems and firmware. This names the first
market to monetize; it does not narrow what h5i covers. The cards stack on the
left and `assets/h5i-ui-session.html` (the static `h5i ui` capture) sits on
the right. The paid tier is labeled "planned" because no paid product exists. The ask seeks design
partners in backend and embedded software teams; say "raising" only once a round
is formally open. Publications come from koukyosyumei.github.io. The "100+ zero-day
vulnerabilities and CVEs" figure is the founder's own count; the homepage
lists only five selected findings, so keep a source for it on hand.

Neither slides nor speaker notes should imply universal product guarantees:
proofs establish stated properties for all modeled inputs under explicit
assumptions, and product boundaries follow `docs/design/design-app-trust.md`.
Do not fill gaps with invented customer numbers, pricing or market statistics.

The session capture on slide 6 used an isolated `H5I_BROWSER_HOME` and
`H5I_PROJECT_HOME`, plus a local HTTP demo with orders 1041/Alice and
1042/Bob. Actual browser navigation, a replay changing the ID, and a finding
populated the UI. It represents a demonstration, not customer evidence.
Runtime scripts and the UI access token are excluded from the artifact; the
iframe is sandboxed and static. `assets/h5i-app-ui.html` (the board Apps
guarantee graph) and `assets/rust-lean-proof.svg` are kept for reuse but no
slide embeds them now.

## Refresh the PDF

From the repository root:

```sh
node docs/pitch/render-pdf.mjs
```

Commit `h5i-pitch-deck.pdf` alongside source edits. The renderer serves `docs/`
locally and uses the deck's print rules for one 1280 × 720 page per slide.
It requires Playwright and a Chromium installation (see the renderer).
Google Fonts supplies the same fonts as the docs; network access is needed
for the intended typography. Wait for `document.fonts.ready` before captures.

When the slide count changes, update the PDF viewer's metadata and accessible
label in `pdf/index.html`. Update the `pitch/` content fingerprint in
`docs/build-content.py`, then run the docs build. Verify all slides at desktop
size, phone widths, keyboard/deep-link navigation and print output.

## Visuals

Keep slides readable at a glance: short labels, cards and one code example at
most. Content-heavy slides carry the `top` class and start near the
top; the others center vertically. Check every slide at 1280 × 720 for
overflow past the folio, at phone widths, and in the PDF.
