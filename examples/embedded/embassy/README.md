# embassy examples, proven

Ports of [embassy](https://github.com/embassy-rs/embassy)'s `examples/`
whose decisions are worth proving. Each one moves the logic into a `no_std`
kernel that Aeneas extracts to Lean, proves it there, and keeps the
peripheral code in a firmware shell that only calls the kernel. The board
is the STM32F4-Discovery (STM32F407VG), as for the thermostat.

```
<name>/kernel      the logic, in the Aeneas subset (host-tested: cargo test)
<name>/proofs      Lean proofs against the extraction in proofs/generated
<name>/h5i-app.toml   which functions are extracted, which theorems are gated
firmware/          one binary per example (cargo build --release --bin <name>)
```

`cargo app check examples/embedded/embassy/<name>` proves one;
`cargo app lint --all examples/embedded` and `h5i-app-xtask extract --check
--all examples/embedded` take all of them. Every gated theorem uses only
`propext`, `Classical.choice` and `Quot.sound`.

| port | original (`examples/…`) | proven | gated |
|---|---|---|---|
| `ws2812` | `stm32f4/ws2812_spi` | each colour encodes to 25 SPI frames, G R B MSB first, then a low trailer; the encoding is injective and decodes back; a 0 bit is high 5/16 of its period, a 1 bit 10/16 | 29 |
| `rtc` | `stm32f4/rtc` | `date` accepts exactly the valid dates 2000–2099; `tick` keeps a date valid and adds one second (wrapping after 2099-12-31 23:59:59); `weekday` is the real day of the week; `format` prints and reads back | 42 |
| `wdt` | `stm32f4/wdt` | the watchdog is petted exactly in the first 5 periods; in the timed model the MCU is alive until 4000 ms and reset then | 12 |
| `button` | `stm32f4/button_exti`, `rp/debounce` | every report follows the press automaton (press, held at 1 s, long-held at 5 s, release with its duration), on time; deadlines and saturating time arithmetic | 37 |
| `flash` | `stm32f4/flash`, `flash_async` | the 12 sectors tile the 1 MiB; `erase_range` takes exactly the ranges that are whole sectors; programming erased flash reads back | 34 |
| `usb_hid_keyboard` | `stm32f4/usb_hid_keyboard` | a report is pending exactly while the host's view differs from the button; a failed write keeps it pending; no repeats; after a bus reset a held key is re-sent; LED bits | 14 |
| `i2c_slave` | `stm32f4/i2c_slave_async` | a complete write of `n` bytes sets the first `min n 8` and keeps the rest; a failed one changes nothing; a read returns the last complete write | 6 |
| `multiprio` | `stm32f4/multiprio` | the bound's arithmetic: `high` and `med` leave the CPU free some of the time, and the CPU accounting below gives `LOW_RESPONSE_MS` = 5812 ms, which it cannot improve | 11 |
| `can` | `stm32f4/can` | every identifier is a valid 11-bit one; the counter visits all 256 frames; the accept-all filter passes everything and an exact filter only its own id; the echo check holds exactly for an unchanged frame | 13 |

## Temporal proofs (Veil)

Three ports also have liveness proofs in `<name>/proofs/temporal`, a Lake
package on Veil's toolchain that runs the **extracted** kernel (or its
constants) in a model of the firmware loop and its environment, as a Veil
transition system, and proves Lentil theorems over every infinite
execution. They are off by default (`[verification]` in `h5i-app.toml`);
`h5i app temporal-check --enable examples/embedded/embassy/<name>` gates
them like the thermostat's, and the Veil workflow runs all three.

| port | proven over every execution |
|---|---|
| `usb_hid_keyboard` | the kernel's view of the host is always right; if the button settles, bus resets stop and a retried write is eventually accepted, the host eventually sees the button for good, however many writes fail |
| `button` | a settled debounced level is eventually the kernel's (`Release` or `Press` reported) and stays; a press held while ticks come and time passes eventually reports `LongHeld` |
| `multiprio` | fixed-priority preemptive scheduling with the kernel's budgets, any task woken late: a round of `low` ends within `LOW_RESPONSE_MS` of being due, and if `low`'s timer fires once due, `low` finishes rounds forever |

The models are trusted: they say what the firmware loop, the USB host,
the debouncing shell and the scheduler (NVIC, executors, time driver) do,
each step through the extracted functions. Weak fairness (`deliver`,
`tick`, `sendOk`, `releaseL`) is the assumption that something kept
possible eventually happens.

## Where the ports differ from the originals

Writing the specifications turned up these; the ports do the proven thing.

- **rtc**: embassy's `DateTime::from` accepts 31 February; `date` refuses
  it, and the weekday handed to the RTC is computed, not typed in.
- **flash**: the original erases 896 KiB..1152 KiB, a second bank the
  F407 does not have; `erase_range` refuses it, and any range that is not
  whole sectors.
- **usb_hid_keyboard**: the original drops a report whose write fails, so
  a lost release leaves the key held on the host; here it stays pending.
- **button**: the original debounce takes any debounced change for a
  press, so a button already down at boot makes its release a "press";
  here reports follow `Press (Held (LongHeld)?)? Release`.
- **wdt**: the original's `i32` counter is incremented forever (the reset
  comes first, but nothing says so); `step` counts only up to `PETS`.
- **i2c_slave**: the driver writes into the shared buffer, so a failed
  transfer leaves it half written; here it is taken only when complete.
- **multiprio**: the original spins with `block_for`, which waits on the
  clock, and says nothing about whether `low` ever finishes; here every
  round has a CPU budget, `low`'s round time has a proven bound, and the
  firmware checks each measured round against it.
- **can**: the original unwraps `StandardId::new(i)` and never checks the
  frame it reads back; both are now proven or checked.

## Trusted

The proofs cover the kernels. Everything they call into is trusted: the
embassy HALs and drivers, the clock trees, DMA, EXTI, the USB stack and
`usbd-hid`'s descriptor, the time driver, and the firmware glue between
peripheral types and kernel types (kept to a few lines per binary).

## Run

The `rtc`, `flash`, `can` and `multiprio` binaries print to USART2 and run
in Renode on its `stm32f4_discovery` platform
(`scripts/embedded/thermostat.resc` with `$elf` pointed at the binary):
`rtc` reads `+1s` for every second, `flash` erases and programs sectors 5
and 11 and refuses the other two ranges, `can` echoes every frame in
loopback, and `multiprio`'s rounds of `low` take about 4 s, within the
5.8 s bound. The others need the board (USB, the
WS2812, the watchdog reset, the button).

## Not ported

The rest of `examples/` is either a thin wrapper around one driver call (blinky,
hello, most of `*_dma`, ...) with no decision to prove, or a large external
stack (networking, Bluetooth, LoRa, display) whose logic is not in the
example.
