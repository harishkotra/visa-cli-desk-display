# Visa CLI Desk Display

Visa CLI Desk Display is a button-operated screen for agent status and recent purchase activity. Press K0 on the ESP32-S3 DIY kit for status and press again for activity. The device runs custom Rust firmware and displays results on its plug-in 1.54-inch LCD. The DIY speaker can announce each request.

**Demo mode** runs with local samples and labels them on the display. **Live mode** calls the official Visa CLI through a bridge running on your Mac and uses Visa’s browser onboarding for owner approval.

<img width="2560" height="1183" alt="2026-11-27 20 01 52" src="https://github.com/user-attachments/assets/48b85d05-ed3d-423f-9558-04785e8a30f9" />



https://github.com/user-attachments/assets/b6d1fb29-18c6-4ab0-bb68-f461d701def8



## Hardware and software

| Part | Role |
| --- | --- |
| ESP32-S3 development board and DIY expansion board | Run firmware and connect the button and LCD |
| 1.54-inch 240×240 ST7789 SPI LCD | Display boot, connection, status, and activity screens |
| K0 / BOOT | Active-low GPIO0 input with software debounce |
| Mini speaker and DIY expansion board | Play short request announcements over I²S |
| Rust, ESP-IDF v5.3.2, `esp-idf-sys`, `esp-idf-hal`, `esp-idf-svc` | Drive the board, LCD, Wi-Fi, and HTTP client |
| Node.js 22 and its standard library | Run the LAN HTTP bridge and launch the local Visa CLI subprocess |
| Visa CLI and MCP over stdio | Read agent status and purchase history in live mode |
| `espflash` and `ldproxy` | Flash and monitor the device, and link the Rust firmware |

The DIY SPI layout is the default. It uses SPI3 with SCLK on GPIO21, MOSI on GPIO47, CS on GPIO41, D/C on GPIO40, reset on GPIO45, and LEDC backlight PWM on GPIO42. The enclosed Box uses a separate i80 build profile selected with `--no-default-features`. [Upstream DIY board wiring](https://github.com/second-state/echokit_box/blob/main/src/boards/base.rs)

## Architecture

```mermaid
flowchart LR
    K0["K0 / GPIO0"] --> FW["ESP32-S3 Rust firmware"]
    FW --> LCD["ST7789 SPI LCD"]
    FW -->|"I²S1 · local voice clips"| Speaker["DIY mini speaker"]
    FW -->|"Wi-Fi · HTTP · device token"| Bridge["Node.js bridge on Mac"]
    Bridge -->|"Demo mode"| Samples["Local sample status and activity"]
    Bridge -->|"Live mode · MCP over stdio"| CLI["Official Visa CLI"]
    CLI --> Visa["Visa CLI service"]
```

```mermaid
sequenceDiagram
    participant U as Builder
    participant D as ESP32-S3
    participant S as DIY speaker
    participant B as Mac bridge
    participant C as Visa CLI
    D->>B: GET /health after DHCP
    opt Live mode
        B->>C: MCP status and connection check
        C-->>B: Structured status
    end
    B-->>D: Service ID and mode
    U->>D: Press K0
    opt Voice enabled
        D->>S: Checking agent status
    end
    D->>B: GET /status
    B-->>D: Display summary
    U->>D: Press K0 again
    opt Voice enabled
        D->>S: Checking recent activity
    end
    D->>B: GET /activity
    B-->>D: Display summary
```

| Route | Live behavior | Demo behavior |
| --- | --- | --- |
| `GET /health` | Check that Visa CLI reports a connected agent | Confirm the local bridge and its mode |
| `GET /status` | Call MCP `status` | Return labeled sample agent status |
| `GET /activity` | Call MCP `history` | Return labeled sample purchase activity |

All three routes require the same `X-Device-Token` header. The bridge sends compact display text. The LCD uses a bundled bitmap font and transfers the screen in bands so the driver can reuse a small DMA buffer. Wi-Fi drops trigger reconnect and another health check. A failed K0 request keeps the current action available for retry.

After starting the bridge, you can exercise the same status route from the Mac using the device token set in that shell.

```sh
curl --fail-with-body --silent --show-error \
  -H "X-Device-Token: $VISACLI_DEVICE_TOKEN" \
  "http://127.0.0.1:${VISACLI_BRIDGE_PORT:-8000}/status"
```

## Run the card-free demo

### Prerequisites

- Assemble the ESP32-S3, expansion board, and LCD, then connect a USB data cable.
- Put the Mac and ESP32-S3 on a trusted LAN with a 2.4 GHz Wi-Fi network available to the board.
- Install the Rust ESP toolchain with the ESP-IDF prerequisites, plus `ldproxy` and `espflash`. Use the `esp` Rust toolchain and ESP-IDF version pinned in [Cargo config](.cargo/config.toml). [ESP Rust setup guide](https://docs.esp-rs.org/book/installation/index.html)
- Install Node.js 22 and make `openssl` available for generating a local device token.

On the original Mac setup, close the current serial monitor before running the helper.

```zsh
zsh run-device.zsh --demo
```

The helper prompts for Wi-Fi settings when needed, starts the bridge on port 8001, builds, and flashes. The LCD should show **VisaCLI demo**. Two K0 presses show sample agent status and purchase activity. Attach the mini speaker to hear “Checking agent status” and “Checking recent activity.” Closing the serial monitor also stops the helper’s bridge process.

The helper uses this workspace’s ESP environment script. On a new machine, activate your own ESP toolchain and use the manual setup below. Set `VISACLI_SERIAL_PORT`, `VISACLI_BRIDGE_HOST`, or `VISACLI_BRIDGE_PORT` when your Mac’s defaults differ.

### Manual setup for a fork

Activate your ESP toolchain in two terminals. In the first, from the repository root, configure and build. Replace the example LAN address with the bridge host’s address.

```zsh
export VISACLI_BRIDGE_PORT=8001
export VISACLI_BACKEND_URL='http://192.168.1.20:8001'
export VISACLI_DEVICE_TOKEN="$(openssl rand -hex 32)"
export VISACLI_WIFI_SSID='your-2.4-GHz-ssid'
read -rs 'VISACLI_WIFI_PASSWORD?Wi-Fi password: '
export VISACLI_WIFI_PASSWORD

cargo +esp build -Zbuild-std=std,panic_abort --locked
node bridge.mjs --demo
```

With the bridge running, flash from the second terminal. Substitute your board’s serial device.

```zsh
espflash flash --port /dev/cu.usbserial-10 --monitor \
  target/xtensa-esp32s3-espidf/debug/visacli-device-firmware-std
```

The Wi-Fi settings and device token are embedded at build time. Treat configured firmware images as local files. The ESP32-to-Mac connection uses HTTP and belongs on a trusted development LAN. Visa account credentials and browser approval stay with the official Visa CLI setup on the Mac.

### Voice prompts on the DIY kit

The macOS runner enables voice in both demo and live mode. For a manual macOS build with voice, use `VISACLI_VOICE=1 cargo +esp build -Zbuild-std=std,panic_abort --locked`. macOS `say` and `afconvert` generate 16 kHz mono PCM clips at build time. The firmware embeds them and plays them locally through I²S1 while the request runs. When K0 retries the bridge health check, the speaker says “Checking connection.” Set `VISACLI_VOICE=0` for a silent runner build.

## Run with a Visa CLI agent

For the original Mac setup, run `zsh run-device.zsh` and follow Visa’s browser approval if prompted. The standard route expects an approved Visa CLI account and an eligible card. Visa’s published test values are for its browser simulation. [Visa CLI quickstart](https://app.visacli.sh/docs/quickstart) · [Visa test values](https://app.visacli.sh/docs/test-values)

For manual live setup, install and connect the official Visa CLI, then start the bridge in the same configured shell used above.

```zsh
node bridge.mjs --check
node bridge.mjs
```

Set `VISACLI_MCP_ENTRY` if the package lives outside your global npm directory. A successful live boot shows **VisaCLI online**. The two screens show agent status and purchase history. A connected account smoke test remains a separate verification step from hardware checks with sample data.

## Debugging

| Symptom | Check |
| --- | --- |
| `Setup required` at boot | Set the firmware environment variables, rebuild, and flash the current ELF |
| Blank LCD on the DIY kit | Confirm the boot log says `EchoKit DIY / SPI` followed by `LCD initialized` |
| LCD works and the speaker stays quiet | Plug the mini speaker into the DIY expansion board, enable voice for the build, and look for `DIY speaker initialized` in the serial log |
| `Could not generate voice prompt` during the build | Run the voice-enabled build in macOS Terminal so `say` can synthesize audio |
| HTTP connection fails | Check the Mac LAN address, bridge port, and listener |
| `Device token rejected` | Match the token used to build firmware with the bridge token |
| Live agent needs setup | Complete Visa CLI onboarding, run `node bridge.mjs --check`, and retry |
| `espflash` stays open after flashing | The serial monitor is active. Ctrl+R resets the board and Ctrl+C closes the monitor |

## Fork and contribute

Once the project is on GitHub, use **Fork**, clone your fork, and create a branch. Replace the example remote with your fork URL.

```sh
git clone https://github.com/YOUR-USER/YOUR-FORK.git
cd YOUR-FORK
git switch -c improve-device-status
```

Start in [firmware orchestration](src/main.rs), [HTTP client](src/backend.rs), [LCD driver](src/display.rs), or the [Mac bridge](bridge.mjs), depending on the change. See the [technical write-up](docs/technical-blog.md) for the data path and design choices.

Before opening a pull request, run the checks below and describe the board profile and hardware behavior you exercised. For visible changes, include a photo or short clip of both K0 screens using sample data.

```sh
cargo +stable fmt --all --check
node --check bridge.mjs
zsh -n run-device.zsh
node bridge.mjs --demo --check
cargo +esp build -Zbuild-std=std,panic_abort --locked
```

### Feature ideas

- Add a last-updated timestamp and a stale-data indicator for interrupted Wi-Fi.
- Add paging for longer histories on the small display.
- Store device settings in ESP-IDF NVS and provision over USB to avoid reflashing when Wi-Fi changes.
- Add a repeatable bridge integration test and CI checks for both board profiles.
- Add selectable agents through Visa CLI’s documented agent parameter and show the selected agent on the LCD.

[Built By Harish Kotra](https://harishkotra.me) · [Checkout my other builds](https://dailybuild.xyz)

## License

MITNC-1.1: MIT-style terms plus a No Capture clause.

Use, copy, modify, merge, publish, distribute and sell this freely, commercial use included.

It is not OSI open source. A lab that trains on public knowledge and then restricts public
research, or VIP-gates frontier models to a hand-picked few, is excluded from the license
until that conduct has been cured publicly for 30 consecutive days.

See [LICENSE](LICENSE) for the full text.
