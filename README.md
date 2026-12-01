# Layer

Layer is a Linux-first desktop file manager built with Tauri 2 and Rust. Browse local folders in icon, list or column view, drag files between windows, and use color labels to find related items. The interface is available in English, Japanese and Simplified Chinese.

![Layer on macOS showing its own development directory in icon view, with the launcher on the left, inspector on the right and path bar at the bottom.](docs/images/layer-development-directory.png)

*Layer browsing its own source tree on macOS, with the Japanese interface selected.*

## Run from source

Install stable Rust with Cargo and the native development tools for your platform. Run the following commands from the project root. The final `-- .` opens the development directory shown above. Omit those two arguments to open your home folder.

### Linux

On Debian 12 or Ubuntu 24.04, install the desktop libraries and build tools first.

```sh
sudo apt update
sudo apt install build-essential pkg-config perl libgtk-3-dev libwebkit2gtk-4.1-dev \
  libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev libglib2.0-bin xdg-utils
cargo run --locked --manifest-path src-tauri/Cargo.toml -- .
```

### macOS and Windows

Install Xcode Command Line Tools on macOS. On Windows, use the MSVC Rust toolchain with Visual Studio C++ Build Tools, WebView2 and Perl for the vendored OpenSSL build. With the native toolchain ready, use the same Cargo entry point. [Tauri platform prerequisites](https://v2.tauri.app/start/prerequisites/)

```sh
cargo run --locked --manifest-path src-tauri/Cargo.toml -- .
```

To run the Rust tests, use `cargo test --locked --manifest-path src-tauri/Cargo.toml`. To build a platform-specific package, install the Tauri v2 CLI, change to `src-tauri` and run `cargo tauri build`.

## Browse and organize files

| Action | How to use it |
| --- | --- |
| Enter a path | Click the last name in the bottom breadcrumb or press **Ctrl/Cmd+L**. Enter opens the folder. Escape cancels. An invalid path stays in the field for editing. |
| Search and navigate | **Ctrl/Cmd+F** searches the current folder. **Alt+Left/Right** follows history and **Alt+Up** opens the parent folder. Click an earlier breadcrumb to jump to that level. |
| Change the view | Use the toolbar to switch between icons, a sortable list and columns. Drag the boundaries to resize columns, sidebar or inspector. Double-click a boundary to reset it, or focus it and use the arrow keys. |
| Resize icons | In icon view, the footer slider changes icon size from 24 to 128 px. Spacing scales with the icons. Names use up to two lines and align beneath the icons. |
| Inspect an item | Select an item for its type, location, modification time and size. The inspector previews small UTF-8 text files and can float in its own window or dock at the right. |
| Select and edit | **Ctrl/Cmd+click** toggles an item, **Shift+click** selects a range and **Ctrl/Cmd+A** selects all visible results. Use **Ctrl/Cmd+Shift+N** to create a folder, **F2** to rename and **F5** to refresh. Linux uses GIO for supported Trash operations. |
| Copy or move | Use **Ctrl/Cmd+C**, **X** and **V** within Layer. Open a second window with **Ctrl/Cmd+N**. Drag onto a folder or empty space in its listing to copy. Hold **Shift** when dropping to move on the same filesystem. |
| Customize the toolbar | Right-click it or open **File actions (…) → Customize toolbar** to add, remove or reorder controls, the search field and spacers. The arrangement is shared by file windows. |
| Set up the launcher | Use **+** at the bottom of the left rail to pin a folder or application. Set the top Home button’s destination in **Settings → Launcher**. The toolbar’s launcher button shows or hides the rail. |

Each file window has its own location, selection and history. If a batch copy or move meets an existing name, Layer preserves the destination and keeps the unfinished items available for another paste.

### Folder icons and color labels

An empty local folder uses a closed icon. A folder with at least one entry, including a hidden item, shows a sheet of paper inside. Unreadable folders and remote directory listings use the closed shape.

Right-click a file or folder to assign one of seven colors. To label several items at once, select them and choose **File actions (…) → Color label**. Choose **No label** to clear the color. Labeling a folder tints its cover while preserving the paper and shading. A dot beside the name also identifies labeled files.

Layer stores labels in extended attributes on Linux and macOS and in named streams on Windows. The filesystem must support the metadata, and the item must be writable. Labels follow local renames, moves and copies made in Layer, including items inside copied folders.

### Paths

The path field accepts absolute paths, paths relative to the current folder, `~/` and `file://` URLs. On Windows, both `C:\Users\Public` and `C:/Users/Public` work. A network share can be entered as `\\server\share` or `file://server/share`. On Linux and macOS, use the mounted location of a volume. Layer currently lists paths that can be represented as UTF-8.

## Appearance and language

Open the separate Settings window from the toolbar or with **Ctrl/Cmd+,**. Preferences apply across windows. Choose light, dark or system appearance, text size from 11 to 20 px, font family and weight. System families offer regular and bold. The bundled Noto catalog supports weights from 100 to 900.

Selecting Noto Sans or Noto Serif downloads the font for the active interface language on first use. The desktop app verifies the size and SHA-256 checksum before caching it. Downloads can be retried from Settings. [Noto font license](ui/Noto-LICENSE.txt)

## Server connections and AI

**Servers.** Configure a connection in **Settings → Servers**. Open the globe in the toolbar to browse SFTP, explicit FTPS, FTP, SMB or HTTPS WebDAV directories. Layer reuses the Rust connection engines from FTP-client. It remembers non-secret connection settings and keeps credentials in memory during the connection. For SFTP, compare the observed host fingerprint with the administrator’s value before connecting. FTPS and HTTPS WebDAV verify certificates. Plain FTP requires explicit opt-in.

**AI.** Choose a provider and model under **Settings → AI**, then open **AI** in the toolbar to send a question. Use **Continue with ChatGPT** in the system browser with an eligible account, or enter an OpenAI, Gemini or Claude API key. Prompts go to the chosen provider. API keys and OAuth tokens stay in Rust process memory. Layer retains the ChatGPT device and registration identifiers for the next sign-in. [Sign in with ChatGPT documentation](https://developers.openai.com/siwc/token-sharing-open-source)

## Development

| Location | Contents |
| --- | --- |
| `src-tauri/` | Rust application, per-window documents, filesystem operations, remote protocols, AI integrations and Tauri configuration. |
| `ui/` | WebView interface, translations, folder artwork, font catalog and toolbar materials. |
| `tools/button-materials/` | Three.js material generator. Run `npm ci` followed by `npm run build` here to regenerate the button surfaces. |
| `docs/images/` | Screenshots used in this README. |

Rust owns browsing state and performs filesystem operations. The WebView sends commands and renders snapshots, including bounded text previews. The button surfaces are rendered ahead of time.

To explore the interface with sample folders in a browser, serve the `ui` directory and open the demo. Use the desktop app for real filesystem operations and detachable windows. [Local demo](http://127.0.0.1:8765/?demo)

```sh
python3 -m http.server 8765 --bind 127.0.0.1 --directory ui
```

## Platform status and roadmap

Debian 12 ARM64 has been tested on a virtual display for startup, folder creation, path entry and cross-window file transfers. Assigning and removing a label through the Linux interface was verified against the file’s extended attribute. The 67 Rust tests passed on both Debian and macOS. The macOS app has been tested with a native window, the settings window and the source directory pictured above.

- 🟢 [Done] Three file views, search and history, independent windows, drag and drop, batch transfers, local color labels and Linux Trash integration.
- 🟢 [Done] Configurable toolbar and launcher, resizable panels and columns, detachable inspector, appearance settings and three interface languages.
- 🟢 [Done] Remote directory browsing and AI integrations for ChatGPT sign-in and the three API-key providers.
- 🟠 [Next] Filesystem change monitoring, cross-filesystem moves, Trash restore and remote file transfers.
- ⭕️ [Pending] Windows runtime verification, native Trash integration on macOS and Windows, and end-to-end AI verification with live credentials.
- 🔴 [Later] External volumes, S3 and Google Drive integration, image/PDF/video previews backed by a Rust renderer, and integration with the system file manager.
