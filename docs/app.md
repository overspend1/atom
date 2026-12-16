# Atom app

The Atom app starts and follows Atom sessions on your computers. It runs on Linux, macOS and Windows, on Android phones and tablets, and on iPhone and iPad. It's one Rust codebase in `apps/atom-app`, with a [Slint](https://slint.dev) interface.

![Desktop: a project](img/desktop-home.png)
![Desktop: approving an edit](img/desktop-approve.png)
![Desktop: a finished reply](img/desktop-chat.png)

<p><img src="img/android-pair.png" width="260" alt="Android: pairing"> <img src="img/android-chat.png" width="260" alt="Android: a session"> <img src="img/ios-home.png" width="260" alt="iPhone: start screen"></p>

Atom itself always runs on a computer. The app is a window onto it:

- **On a desktop**, “This computer” starts `atom serve --local` in the background and runs sessions in your own folders. The desktop downloads include the `atom` command, so this works on first start.
- **On a phone, or for another computer**, pair the app with a computer that runs `atom serve`. You can then open its projects, start or resume chats, approve commands and follow a long task from the couch.

## Install

Get these from the [releases page](https://github.com/riz3y0/atom/releases):

| System | File | Notes |
|---|---|---|
| Linux x64 / ARM64 | `Atom-linux-*.tar.gz` | Unpack it and run `./install.sh` to add Atom to your app menu, or run `./atom-app` directly. |
| macOS | `Atom-macos-arm64.zip` (Apple silicon), `Atom-macos-x86_64.zip` (Intel) | The app isn't notarized. The first time, right-click **Atom** and choose **Open**, or run `xattr -dr com.apple.quarantine Atom.app`. |
| Windows x64 | `Atom-windows-x86_64.zip` | Unpack it and run `atom-app.exe`. Keep `atom.exe` next to it. |
| Android 8+ | `Atom-android.apk` | Open the file on the phone and allow installing from your browser or file manager. |
| iPhone / iPad (iOS 15+) | `Atom-ios.ipa` | Unsigned. Install it with AltStore, Sideloadly or TrollStore, which sign it for your device. |

## Pair a phone with a computer

1. On the computer, run `atom serve`. By default it listens on the computer's Tailscale address. On a home network, use `atom serve --addr 192.168.1.20` with the computer's LAN address.
2. In the app, tap **Add a computer**. Enter the address it printed and the 8-letter code.
3. Tap the computer to see its sessions and projects.

The phone and the computer must reach each other: the same Wi-Fi or both on Tailscale. Keep `atom serve` running (in `tmux`, or as a service) while you use the app. Pairing works as in [clustering](manual.md#clustering): the code is used once, and every request is signed with a key that never crosses the network. A paired phone has full access to that computer, like any paired machine.

## Using it

- **Running now** lists sessions that are open on the computer. Open one to follow it. It keeps running if you leave the chat or close the app.
- **Projects** are folders where Atom has worked. **Open a folder** browses the computer and starts work anywhere. A project's page starts a task straight away, lists its past sessions (with search once there are many) and suggests a first task in a new folder.
- On a wide window the sidebar keeps the computer switcher, running sessions, projects and the open project's recent chats in view. On a phone, pages slide in and **Back** returns.
- In a chat, type a request and press **Enter** on desktop (**Shift+Enter** adds a new line) or the send button on a phone. While Atom works, the button stops the turn. A message you send meanwhile runs after the current turn.
- Replies render Markdown: headings, lists, tables, quotes, links and syntax-highlighted code blocks, each with a **Copy** button. The model's reasoning folds into a **Thought for N s** row you can open.
- Tool calls show as cards: edits and new files with their line counts and a numbered diff, commands with their output. Tap a card to open it.
- Approve or deny commands and edits in the card above the input; edits show the exact diff first. **Always** stops asking for this session, as does the **Auto-approve** chip.
- When Atom makes a plan, the **Plan** panel above the input shows progress and the current step.
- The ring at the top shows how full the context is; the **⋮** menu has token use, **Compact the context**, **Copy session ID** and **Clear the conversation**. Tap the model name to search and switch models; **Effort** sets the reasoning effort. Type `/` for commands: `/model`, `/effort`, `/compact`, `/clear`, `/stop`, `/auto`.
- **Settings** has the text size, auto-approve for new sessions and (on desktop) whether Enter sends.
- Desktop shortcuts: **Ctrl+N** new chat, **Ctrl+K** models, **Ctrl+,** settings, **Esc** closes a menu, stops a turn or goes back.

## Build it yourself

You need Rust. On Linux, also the fontconfig and xkbcommon development packages (`libfontconfig1-dev libxkbcommon-dev` on Debian and Ubuntu).

```sh
cd apps/atom-app
cargo run --release
```

The app finds `atom` next to its own executable, in `ATOM_BIN`, or on your PATH.

- **Android:** install the Android SDK (build-tools, a platform) and NDK, then `cargo install cargo-ndk`. Run `ANDROID_HOME=… ANDROID_NDK_HOME=… android/build-apk.sh` to get `target/android/atom-android.apk`. Set `KEYSTORE` and `KEYSTORE_PASS` to sign with your own key; otherwise it uses a throwaway debug key.
- **iOS** (on a Mac): `cargo build --release --target aarch64-apple-ios --bin atom-app`, then run `packaging/package-ios.sh aarch64-apple-ios` from the repository root.
- **Desktop bundles:** after `cargo build --release --target T` in both the repository root and `apps/atom-app`, `packaging/package.sh NAME T` makes the archive CI publishes.

CI builds every bundle in `.github/workflows/ci.yml` (`app-*` jobs).

## How it talks to Atom

The app speaks a small JSON protocol over HTTP, under `/app/` on the `atom serve` port. Every request uses the same peer signature as clustering. `atom serve --local` is the desktop variant: it listens on 127.0.0.1 with a random key, prints `{url, peer, secret, name, version}` as one line, and stops when its stdin closes.

| Path | Body | Answer |
|---|---|---|
| `/app/info` | | computer name, OS, version, home folder, sign-in state, model, recent projects, open sessions |
| `/app/ls` | `{path}` | the subfolders of `path` (default: home), with which ones are git repositories |
| `/app/sessions` | `{cwd}` | saved sessions for a folder |
| `/app/open` | `{cwd, resume, auto}` | starts a session (`resume`: an id or `"last"`) and returns `{sid, …}` |
| `/app/running` | | open sessions |
| `/app/events` | `{sid, after, wait_ms}` | events after sequence number `after`, waiting up to 25 s for one (long poll) |
| `/app/send` | `{sid, text}` | sends a prompt; while a turn runs, it waits for that turn to end |
| `/app/answer` | `{sid, ask, value}` | answers an approval (`y`, `a`, `n`) or a question |
| `/app/cmd` | `{sid, op, …}` | `cancel`, `auto`, `model`, `effort`, `compact`, `clear`, `resume`, `models`, `history` |
| `/app/close` | `{sid}` | ends a session |

Events are JSON objects named by `ev`: streamed `text` and `reasoning`, `tool` and `call` (a tool call starting, or waiting for approval or its turn, with `id`, `name` and a one-line `summary`; edits also carry `input`: `{path, content}` for `write`, `{path, old_string, new_string, edits}` for `edit`, `{diff}` for `patch`, each string cut at 16 KB, so the app can draw the diff), `tail` and `tool_out` (output so far and the result), `ask` and `input` (approvals and questions), `todos`, `stats`, `state`, `models`, `session` (the history, its tool entries with the same `input`), `done` and `idle`.

Each session runs in its own `atom __app_worker` process in the project folder, so a crash in one doesn't take down the server or the others. The server keeps the last 100,000 events of each session. A client that falls further behind gets `reset` and a fresh history.

## Licence

The interface uses Slint under its [Royalty-free licence](https://slint.dev/terms-and-conditions#royalty-free), which is why the About page shows the Slint badge.

The app bundles the [Inter](https://rsms.me/inter/) and [JetBrains Mono](https://www.jetbrains.com/lp/mono/) fonts, both under the SIL Open Font License (`apps/atom-app/fonts/OFL-*.txt`).
