<div align="center">

# FrameLauncher

**A lightweight, fast, and clean Minecraft launcher built with Rust and Tauri v2.** 

Zero ads. Zero telemetry. Zero bloat.

[![GitHub release](https://img.shields.io/github/v/release/bluverse-dev/FrameLauncher?style=flat-square&color=38bdf8)](https://github.com/bluverse-dev/FrameLauncher/releases)
[![License](https://img.shields.io/github/license/bluverse-dev/FrameLauncher?style=flat-square&color=64748b)](LICENSE)
[![Platform](https://img.shields.io/badge/platform-Windows%20x64-0ea5e9?style=flat-square)]()
[![VirusTotal](https://img.shields.io/badge/VirusTotal-0%2F60%20Clean-22c55e?style=flat-square)](https://www.virustotal.com/gui/file/a48f0641d0df78cfb6d7b8aed64202cdde72273c08e559ce3068b94b2da843b5)

[Download Latest Release](https://github.com/bluverse-dev/FrameLauncher/releases/latest) • [Report a Bug](https://github.com/bluverse-dev/FrameLauncher/issues)

</div>

---

## ✨ Features

* **Built-in Modrinth Hub:** Browse and install modpacks, mods, shaders, and resource packs in a couple of clicks without leaving the launcher.
* **Account Flexibility:** Full support for **Ely.by** accounts (with skins) as well as **Offline** mode.
* **Smart Java Management:** Automatically detects installed Java runtimes or downloads the exact version required for your Minecraft instance.
* **Modloader Support:** Seamless support for Vanilla, Fabric, Quilt, NeoForge, and Forge.
* **Clean Instance Folders:** Human-readable folder names instead of confusing UUID strings—easy to back up, share, or tweak manually.
* **Ultra-Lightweight:** Built on Rust + Tauri v2 (~4.8 MB installer) instead of heavy Electron wrappers. Instant startup and minimal RAM usage.

---

## 📸 Screenshots

| Home Screen | Modrinth Browser |
| :---: | :---: |
| ![Main Menu](https://github.com/user-attachments/assets/7f548efe-b97c-469e-bd28-13b5bd52bac2) | ![Modrinth Hub](https://github.com/user-attachments/assets/52f847b0-d600-4ae8-b864-28f2d0c547ef) |

---

## 🚀 Installation

1. Go to the [**Releases**](https://github.com/bluverse-dev/FrameLauncher/releases/latest) page.
2. Download **latest .msi release** (recommended) or .exe.
3. Run the installer and launch **FrameLauncher**.

### Security & Antivirus Notice
* The official `.msi` installer is verified clean on [**VirusTotal (0/62)**](https://www.virustotal.com/gui/file/a48f0641d0df78cfb6d7b8aed64202cdde72273c08e559ce3068b94b2da843b5).
* Because the binary is not signed with a paid EV certificate yet, Windows SmartScreen may show a *"Windows protected your PC"* prompt on first run—click **More info → Run anyway** (or use the `.msi` installer).

---

## 🛠️ Building from Source

### Prerequisites
* [Rust](https://www.rust-lang.org/tools/install) (latest stable)
* [Node.js](https://nodejs.org/) (v18+)
* [Tauri v2 Prerequisites](https://v2.tauri.app/start/prerequisites/) (WebView2 & Visual Studio C++ Build Tools on Windows)

### Steps
```bash
git clone [https://github.com/bluverse-dev/FrameLauncher.git](https://github.com/bluverse-dev/FrameLauncher.git)
cd FrameLauncher
npm install
npm run tauri build
