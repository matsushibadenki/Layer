# Layer

Layer is a Linux-first desktop file manager built with Tauri 2 and Rust. Browse local folders in icon, list or column view, drag files between windows, and use color labels to find related items. The interface is available in English, Japanese and Simplified Chinese.

![Layer on macOS showing its own development directory in icon view, with the launcher on the left, inspector on the right and path bar at the bottom.](docs/images/layer-development-directory.jpg)

![Layer on macOS showing its own development directory in list view, with the launcher on the left, inspector on the right and path bar at the bottom.](docs/images/layer-development-directory2.jpg)

_Layer browsing its own source tree on macOS, with the Japanese interface selected._

## Run from source

Install stable Rust with Cargo and the native development tools for your platform. Run the following commands from the project root. The final `-- .` opens the development directory shown above. Omit those two arguments to open your home folder.

### Linux

On Debian 12 or Ubuntu 24.04, install the desktop libraries and build tools first.

```sh
sudo apt update
sudo apt install build-essential pkg-config perl libgtk-3-dev libwebkit2gtk-4.1-dev \
  libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev libglib2.0-bin xdg-utils \
  gstreamer1.0-plugins-good gstreamer1.0-libav
cargo run --locked --manifest-path src-tauri/Cargo.toml -- .
```

### macOS and Windows

Install Xcode Command Line Tools on macOS. On Windows, use the MSVC Rust toolchain with Visual Studio C++ Build Tools, WebView2 and Perl for the vendored OpenSSL build. With the native toolchain ready, use the same Cargo entry point. [Tauri platform prerequisites](https://v2.tauri.app/start/prerequisites/)

```sh

```

To run the Rust tests, use `cargo test --locked --manifest-path src-tauri/Cargo.toml`. To build a platform-specific package, install the Tauri v2 CLI, change to `src-tauri` and run `cargo tauri build`.

On macOS, Layer opens protected locations such as Desktop, Documents and Downloads when you navigate into them. macOS asks for consent on first access. For builds that retain consent across updates, build the app bundle with the same Apple signing identity each time. Set `APPLE_SIGNING_IDENTITY` when running the Tauri build. An ad-hoc signature identifies a specific build, so macOS may prompt again after a rebuild. [Apple code signing requirements](https://developer.apple.com/documentation/technotes/tn3127-inside-code-signing-requirements/) · [Tauri macOS signing](https://v2.tauri.app/distribute/sign/macos/)

## Browse and organize files

| Action                 | How to use it                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          |
| ---------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Preview files          | Select **Image Viewer** next to **Column view**. Choose a file from the thumbnail strip or use the left and right arrow keys. **Image Viewer Grid** shows the folder as thumbnails. Use the bottom-right slider in either view to resize thumbnails. Each view saves its size separately. Double-click a file or press **Enter** to inspect it in the viewer. Pinch over the main image to zoom and drag the enlarged image to pan. The viewer plays supported video and audio and previews small text files. Open other formats in their default app. |
| Enter a path           | Click the last name in the bottom breadcrumb or press **Ctrl/Cmd+L**. Enter opens the folder. Escape cancels. An invalid path stays in the field for editing.                                                                                                                                                                                                                                                                                                                                                                                          |
| Search and navigate    | **Ctrl/Cmd+F** searches the current folder. **Alt+Left/Right** follows history and **Alt+Up** opens the parent folder. Click an earlier breadcrumb to jump to that level.                                                                                                                                                                                                                                                                                                                                                                              |
| Change the view        | Use the toolbar to switch between icons, a sortable list and columns. Drag the boundaries to resize columns, sidebar or inspector. Double-click a boundary to reset it, or focus it and use the arrow keys.                                                                                                                                                                                                                                                                                                                                            |
| Browse the folder tree | Toggle **Folder Tree** after the view buttons. Use the chevrons to expand folders, or select a folder to open it in the pane on the right. Drag the divider to resize the tree. The right pane keeps its selected view.                                                                                                                                                                                                                                                                                                                                |
| Adjust the file list   | Drag the right edge of a heading to resize its column, or double-click the divider to fit the visible content. Right-click or Control-click a heading to show or hide Name, Modified, Size, Kind and Color Label. Keep at least one column visible. Layer saves the visible columns and their widths. Click a heading to sort by it and click again to reverse the order. The chevron shows the current direction.                                                                                                                                     |
| File permissions       | Show **Permissions** from the list header menu. From an item’s menu, use **Change Permissions…** to edit owner, group and other access on Linux and macOS. On Windows, the column and editor show the read-only attribute of regular files.                                                                                                                                                                                                                                                                                                            |
| Resize icons           | In icon view, the footer slider changes icon size from 24 to 128 px. Spacing scales with the icons. Names use up to two lines and align beneath the icons.                                                                                                                                                                                                                                                                                                                                                                                             |
| Inspect an item        | Select an item for its type, location, modification time and size. The inspector previews small UTF-8 text files and can float in its own window or dock at the right.                                                                                                                                                                                                                                                                                                                                                                                 |
| Select and edit        | **Cmd+click** on macOS or **Ctrl+click** on Linux and Windows toggles an item, **Shift+click** selects a range and **Ctrl/Cmd+A** selects all visible results. Use **Ctrl/Cmd+Shift+N** to create a folder, **F2** to rename and **F5** to refresh. Right-click an item (Control-click on macOS) for file actions.                                                                                                                                                                                                                                     |
| File and folder menu   | Open with an application, reveal the enclosing folder, get info, rename, duplicate, compress to ZIP, make an alias, preview, copy, share or move to Trash. The menu includes color labels, copying pathnames and opening a terminal. ZIP and Duplicate choose an unused name in the same folder.                                                                                                                                                                                                                                                       |
| Copy or move           | Use **Ctrl/Cmd+C**, **X** and **V** within Layer. Open a second window with **Ctrl/Cmd+N**. Drag onto a folder or empty space in its listing to copy. Hold **Shift** when dropping to move. Linux also supports moving between filesystems with Shift-drag or cut and paste.                                                                                                                                                                                                                                                                           |
| Customize the toolbar  | Right-click it or open **File actions (…) → Customize toolbar** to add, remove or reorder controls, the search field and spacers. The arrangement is shared by file windows.                                                                                                                                                                                                                                                                                                                                                                           |
| Set up the launcher    | Use **+** at the bottom of the left rail to pin a folder or application. Set the top Home button’s destination in **Settings → Launcher**. The toolbar’s launcher button shows or hides the rail.                                                                                                                                                                                                                                                                                                                                                      |

Each file window has its own location, selection and history. Native filesystem notifications refresh the current directory and the directories shown in column view after external edits. Background updates preserve the search and path input. If the current directory disappears, Layer opens the nearest existing parent. Use **F5** on mounts that do not deliver change notifications. If a batch copy or move meets an existing name, Layer preserves the destination and keeps the unfinished items available for another paste.

### Folder icons and color labels

An empty local folder uses a closed icon. A folder with at least one entry, including a hidden item, shows a sheet of paper inside. Unreadable folders and remote directory listings use the closed shape.

Right-click a file or folder and select one of seven color dots. Choose **Tags…** to change or clear the label. To label several items at once, select them and choose **File actions (…) → Color label**. Choose **No label** to clear the color. Labeling a folder tints its cover while preserving the paper and shading. A dot beside the name also identifies labeled files.

Layer stores labels in extended attributes on Linux and macOS and in named streams on Windows. The filesystem must support the metadata, and the item must be writable. Labels follow local renames, moves and copies made in Layer, including items inside copied folders.

### Paths

The path field accepts absolute paths, paths relative to the current folder, `~/` and `file://` URLs. On Windows, both `C:\Users\Public` and `C:/Users/Public` work. A network share can be entered as `\\server\share` or `file://server/share`. On Linux and macOS, use the mounted location of a volume. Layer currently lists paths that can be represented as UTF-8.

## Appearance and language

Open the separate Settings window from the toolbar or with **Ctrl/Cmd+,**. Preferences apply across windows. Choose light, dark or system appearance, text size from 11 to 20 px, font family and weight. System families offer regular and bold. The bundled Noto catalog supports weights from 100 to 900.

Selecting Noto Sans or Noto Serif downloads the font for the active interface language on first use. The desktop app verifies the size and SHA-256 checksum before caching it. Downloads can be retried from Settings. [Noto font license](ui/Noto-LICENSE.txt)

## Server connections and AI

**Servers.** Configure a connection in **Settings → Servers**. Open the globe in the toolbar to browse SFTP, Google Cloud FTP, FTP, explicit FTPS, HTTPS WebDAV, Amazon S3 and compatible storage, SMB 2/3, or Google Drive directories. Layer reuses the Rust connection engines from FTP-client. It remembers non-secret connection settings and keeps credentials in memory during the connection. For SFTP, use **SSH Keys** to select a private key from `~/.ssh` and see its public-key pair. **Choose Key** opens a key stored elsewhere. Verify the host fingerprint with the administrator before connecting. FTPS and HTTPS WebDAV verify certificates. Plain FTP requires explicit opt-in.

**Google Cloud FTP (SFTP).** Enter the endpoint hostname, port, and Cloud FTP username. Choose the SSH private key paired with the registered public key, enter its passphrase if needed, and verify the SSH host fingerprint before connecting.

**Amazon S3 / S3-compatible.** Enter the bucket, region, and access keys. Include the session token for temporary AWS credentials. Compatible providers can use a custom HTTPS endpoint and path-style URLs. Set an initial prefix to open a specific folder. Listing an AWS bucket requires `s3:ListBucket`. [Amazon S3 ListObjectsV2](https://docs.aws.amazon.com/AmazonS3/latest/API/API_ListObjectsV2.html)

**Google Drive.** Enable the Drive API in a Google Cloud project and create a Desktop app OAuth client. In **Settings → Servers**, choose **Google Drive**, import its OAuth JSON, and authorize read-only access in your browser. Select **Connect**, then use the toolbar globe to browse My Drive, items shared with you, and shared drives. Select a file to open it in Google Drive. To upload, enable **Allow uploads to Google Drive** before authorizing and grant the requested Drive access. Layer keeps the imported credentials and authorization in memory until it exits. [Google Desktop OAuth setup](https://developers.google.com/identity/protocols/oauth2/native-app)

**Remote transfers.** Open the toolbar globe after connecting. Use **Upload Files** or **Upload Folder** to add a transfer. The download button next to a file or folder opens the destination picker. Folder transfers preserve empty directories and skip symbolic links. Downloads are staged alongside the destination before publication. SFTP, FTP/FTPS, SMB and WebDAV also stage folder uploads before publishing. S3 uses directory markers and Google Drive creates folders directly. Google Docs, Sheets and Slides export as DOCX, XLSX and PPTX. Layer stages downloads next to the destination and commits them after verification. Uploads check for name conflicts. On FTP servers that permit a rename to overwrite a file, a separate client writing the same name during the final rename can still race that check.

**Transfer queue.** Open **Transfer Queue** from the sidebar or the server browser. Layer saves jobs and completed items in SQLite. After a restart, reconnect to the original server and resume an interrupted job. A file that was in progress starts again from its beginning; completed files are retained. A name conflict stops the transfer. Credentials are entered again as required.

**Server bookmarks.** In the server browser, choose **Add Server Bookmark** to save the open location. The sidebar opens it on an existing matching connection or loads the connection settings for sign-in. Use the bookmark's context menu to rename or remove it. Bookmarks store server settings and paths.

**AI.** Choose a provider and model under **Settings → AI**, then open **AI** in the toolbar to ask a question in a separate window. The header shows the active model and opens the AI settings. Use **Continue with ChatGPT** in the system browser with an eligible account, or enter an OpenAI, Gemini or Claude API key. Prompts go to the chosen provider. API keys and OAuth tokens stay in Rust process memory. Layer retains the ChatGPT device and registration identifiers for the next sign-in. [Sign in with ChatGPT documentation](https://developers.openai.com/siwc/token-sharing-open-source)

## Development

| Location                  | Contents                                                                                                                  |
| ------------------------- | ------------------------------------------------------------------------------------------------------------------------- |
| `src-tauri/`              | Rust application, per-window documents, filesystem operations, remote protocols, AI integrations and Tauri configuration. |
| `ui/`                     | WebView interface, translations, folder artwork, font catalog and toolbar materials.                                      |
| `tools/button-materials/` | Three.js material generator. Run `npm ci` followed by `npm run build` here to regenerate the button surfaces.             |
| `docs/images/`            | Screenshots used in this README.                                                                                          |

Rust owns browsing state and performs filesystem operations. The WebView sends commands and renders snapshots, including bounded text previews. Three.js renders a fine recessed groove around each button. Both sides of the groove share the surrounding surface height and color. A narrow specular reflection and a softer satin highlight follow the inner edge. Pressed and selected controls deepen the groove under the same upper-left light.

To explore the interface with sample folders in a browser, serve the `ui` directory and open the demo. Use the desktop app for real filesystem operations and detachable windows. [Local demo](http://127.0.0.1:8765/?demo)

```sh
python3 -m http.server 8765 --bind 127.0.0.1 --directory ui
```

## Platform status and roadmap

Debian 12 ARM64 has been tested on a virtual display for startup, folder creation, path entry and cross-window file transfers. The local item and column menus were exercised in the Linux WebKitGTK window. Checks covered ZIP contents, symbolic-link targets, Trash recovery metadata, seven label colors, multi-item clipboard operations and opening a terminal in the selected folder. Mousepad opened the selected file, Thunar selected it in its enclosing folder, and Thunderbird displayed it as an attachment in an unsent draft. The Linux Rust suite includes cross-mount transfers between a disk-backed directory and tmpfs. The macOS app has been tested with a native window, the settings window and the source directory pictured above.

- 🟢 [Done] Three file views, search and history, independent windows, drag and drop, batch transfers, local color labels and Linux Trash integration.
- 🟢 [Done] Configurable toolbar and launcher, resizable panels and columns, detachable inspector, appearance settings and three interface languages.
- 🟢 [Done] Remote directory browsing for all eight server protocols and AI integrations for ChatGPT sign-in and the three API-key providers.
- 🟢 [Done] Resizable folder tree alongside the file views, with on-demand local and remote folder listings.
- 🟢 [Done] Native change monitoring for open local directory views.
- 🟢 [Done] Configurable list columns and local item context menus. macOS uses Finder aliases, Quick Look and the system sharing picker. Linux creates symbolic links and opens an email draft for file sharing. Windows creates shortcuts. Linux and Windows preview small text files and show metadata for other items.
- 🟢 [Done] Linux cross-filesystem moves for cut/paste and Shift-drag. Layer stages the copy using GNU coreutils, checks the source for changes and flushes the destination before removing the source. Existing names are preserved. Nested mount points must be unmounted before moving their parent.
- 🟢 [Done] Remote file and folder transfers, checkpointed transfer queue, server bookmarks and SSH key selection.
- 🟠 [Next] Restore items from Trash and add byte-level transfer resumption where supported.
- 🔴 [Later] Extend cross-filesystem moves to macOS and Windows.
- ⭕️ [Pending] Windows runtime verification and end-to-end verification with live AI, Google Cloud FTP and Amazon S3 credentials.
- 🔴 [Later] External volumes, image/PDF/video previews backed by a Rust renderer, and integration with the system file manager.
