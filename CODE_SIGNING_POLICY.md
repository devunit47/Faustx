# Code Signing Policy

## Overview

This document describes the build, code signing, privacy, and security policy for **Faustx** (`https://github.com/devunit47/Faustx`), an open-source (`MIT OR Apache-2.0`) Windows trade companion and price-check overlay for Path of Exile 1 and Path of Exile 2.

## SignPath Foundation Attribution

For official Windows releases signed through SignPath:

> **Free code signing provided by [SignPath.io](https://signpath.io/), certificate by [SignPath Foundation](https://signpath.org/)**

*(Note: Releases published prior to SignPath onboarding are unsigned and verified via `SHA256SUMS.txt` on GitHub Releases.)*

## Build and Signing Process

- **Public CI builds only**: Official release binaries (`faustx-app.exe` and `faustx-mcp.exe`) are built exclusively on GitHub-hosted `windows-latest` runners via the public workflow [`.github/workflows/release.yml`](.github/workflows/release.yml) directly from tagged commits in this repository.
- **No local signing**: Binaries built on a developer's personal workstation are never signed or published as official releases.
- **Scope of signed artifacts**: Only first-party executables built from this repository's open-source code are signed. No proprietary or third-party binaries are bundled.
- **Approval gate**: Release signing requests require explicit approval by the project Approver before signed artifacts are published on [GitHub Releases](https://github.com/devunit47/Faustx/releases).

## Team Roles

Faustx is currently maintained by a solo maintainer with the following roles:

- **Author / Committer / Reviewer**: [@devunit47](https://github.com/devunit47) — responsible for source code, dependency updates, pull request reviews, and build/release workflows.
- **Approver**: [@devunit47](https://github.com/devunit47) — responsible for reviewing release builds and approving code signing requests.

Multi-factor authentication (MFA) is enforced on all GitHub and SignPath accounts used to maintain and sign this project.

## Privacy Policy and Network Behavior

Faustx is designed to respect user privacy and system security:

- **No telemetry or automatic crash uploads**: Faustx does not collect telemetry, analytics, advertising identifiers, or usage statistics, and never uploads logs or crash reports automatically. Diagnostic bundles are written locally (`%LOCALAPPDATA%\Faustx\diagnostics\`) only when explicitly requested by the user.
- **Transparent network requests**: Network connections are limited strictly to the following services required for the application's documented features:
  1. **Official Path of Exile Trade & static data endpoints** (`pathofexile.com` / `jp.pathofexile.com`) — for league list synchronization, user-initiated price checks, user-initiated dictionary updates, and Periodic Search (Polling). When enabled, Faustx polls Official Trade for one watched trade about every 60 seconds. The checks are non-real-time and use no WebSocket connection. Polling starts disabled on every launch and runs only after the user enables it.
  2. **poe.ninja** — for reference item pricing and currency exchange rate lookups.
  3. **GitHub Releases API** (`api.github.com/repos/devunit47/Faustx/releases`) — for optional update checks (at most once every 24 hours on startup; can be disabled in Settings or `settings.json`).
- **Local data only**: Settings, saved trades, search history, logs, and synced dictionaries are stored locally under `%LOCALAPPDATA%\Faustx`. Uninstalling Faustx simply requires deleting the extracted folder and (optionally) `%LOCALAPPDATA%\Faustx`; no system files, drivers, or registry auto-start entries are installed.

## Game Interaction & Compliance

Faustx operates independently of the Path of Exile client and follows the [Grinding Gear Games Developer Policy](https://www.pathofexile.com/developer/docs/reference):

- No game memory reading or writing, no code injection, and no network packet interception.
- The Windows keyboard hook is used solely to listen for configured hotkeys (restricted to active Path of Exile / Faustx windows by default) and never logs or transmits arbitrary keystrokes.
- Item copy and chat actions only run on explicit user input; chat actions default to copy-only, and direct chat sending (when opted in) sends at most one message per user action.
- Local `Client.txt` log monitoring is disabled by default on every launch and only reads trade whisper lines when enabled by the user.

## Verifying Releases

Users can verify official releases from [GitHub Releases](https://github.com/devunit47/Faustx/releases):

1. Verify the archive checksum against the `SHA256SUMS.txt` file attached to the same release.
2. For SignPath-signed releases, right-click `faustx-app.exe` or `faustx-mcp.exe` → **Properties → Digital Signatures** and confirm a valid signature issued to **SignPath Foundation**.

## Reporting Security or Signing Concerns

If you discover a security vulnerability, suspect that a distributed binary does not match the public source code, or believe this policy has been violated, please follow the reporting instructions in [SECURITY.md](SECURITY.md).
