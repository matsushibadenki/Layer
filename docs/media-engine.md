# Native conversion and AV2 decoding

Layer currently converts files with FFmpeg. The first native AV2 milestone is a first-frame preview on Linux. Exporting AV2 requires a separately chosen encoder and container writer.

## Where the work belongs

| Responsibility | Existing code or planned integration |
| --- | --- |
| Conversion jobs and presets | `src-tauri/src/conversion.rs` owns preset IDs, input checks, concurrency, temporary outputs and collision-safe publication. Keep both UI entry points on `convert_media_file`. |
| Output engine | `main.rs` injects `ffmpeg::Ffmpeg` into `conversion::State`. A native backend can implement `Engine::prepare` and `PreparedEngine::write_output` against the same staged path. Executable download, verification and FFmpeg arguments belong in `ffmpeg.rs`. |
| Input decoding | Probe the container and video track in Rust when a preview or conversion is requested. The extension-based `conversion::input_kind` is a coarse file-list classification. A decoder consumes compressed packets and returns pictures with timestamps. |
| Preview | Share the native decoder between a bounded first-frame request and conversion jobs. Route thumbnails, column previews and the inspector through the existing viewer access checks and asset leases. Keep full decoded planes in Rust. Pass preview URLs or renderer state to the WebView. Use wgpu for playback presentation and color conversion when that stage is implemented. |

## Reusable Rust library

Starting with the AV2 probe, put new codec and conversion code in a self-contained Cargo library under `crates/media-engine/`. Layer will consume its public API as a path dependency. Keep the manifest, build instructions, native dependency versions, notices and codec tests with the library so another Rust project can take the directory or depend on a tagged release. Keep the temporary dav2d checkout outside the build.

| Owner | Contract |
| --- | --- |
| Library | Probe an input, report supported decode and encode operations, decode a frame or encode to a caller-supplied destination. Accept Rust paths or I/O handles and typed codec options. Return typed results and errors. Allow the caller to observe progress and request cancellation. |
| Codec backends | Keep AV2 decoding, JPEG XL reading and writing, and future export backends independently selectable. Isolate native bindings, buffer ownership and platform details inside each backend. A consumer that only needs JPEG XL should be able to build that backend independently. |
| Layer adapter | Validate the selected file, translate saved preset values into library options, and pass a staged output to the library. Own downloads, job scheduling, final filenames, Tauri events and localized messages. Keep the current preset IDs and `convert_media_file` command when switching implementations. |

The existing `Engine::prepare` receives a Tauri `AppHandle`. Keep that trait on the Layer side and implement it with an adapter that calls the library. Decoder frames stay in native memory with an explicit lifetime. The viewer can upload them to wgpu; a headless export can pass them to an encoder. The public codec API should compile independently of Tauri, the WebView and the renderer.

**Acceptance check.** For each new backend, build a small consumer outside the Layer workspace with only the documented library dependency and codec prerequisites. The Linux AV2 probe is the first consumer. For JPEG XL, have the consumer decode a fixture, encode a lossless copy to a temporary destination and reopen it to compare pixels. Run the same library tests when integrating the backend on macOS and Windows.

## Reproducing the decoder reference

The temporary checkout was clean at VideoLAN revision `cf399e2418079b9901a70ec385ca2a9af699f74a`. Its header declares API version 1.0.0. The revision identifies the implementation and its bitstream assumptions. Record the revision and checksum of each future test vector alongside its expected result. The root `dav2d/` directory can be removed after review. Cargo, Meson and Tauri packaging do not need that checkout to build Layer. [Reviewed VideoLAN tree](https://code.videolan.org/videolan/dav2d/-/tree/cf399e2418079b9901a70ec385ca2a9af699f74a)

- **Input.** Start with an IVF fixture. The reference reader checks the DKIF signature and AV02 FourCC. Demux packets and carry their time base and timestamps into the decoder. Include an AV01 control so the probe distinguishes AV1 from AV2. [IVF reader at the reviewed revision](https://code.videolan.org/videolan/dav2d/-/blob/cf399e2418079b9901a70ec385ca2a9af699f74a/tools/input/ivf.c)
- **Decode loop.** Initialize with default settings, set a frame pixel limit, and open a context. When input returns EAGAIN, receive pictures before retrying unconsumed input. At end of input, send a null packet and drain to EOF. Wrap input references, pictures and the context in Rust owners so cancellation, errors and early thumbnail returns release resources. [Decoder API](https://code.videolan.org/videolan/dav2d/-/blob/cf399e2418079b9901a70ec385ca2a9af699f74a/include/dav2d/dav2d.h)
- **Pictures.** Preserve plane strides in bytes, chroma layout, bit depth and color metadata. Compare visible plane samples against reference checksums before testing RGB conversion or GPU presentation. Bound queued frames and cancel obsolete requests when the user changes the selected file. [Picture layout](https://code.videolan.org/videolan/dav2d/-/blob/cf399e2418079b9901a70ec385ca2a9af699f74a/include/dav2d/picture.h)

## Delivery order

1. 🟠 [Next] Build the standalone Linux probe as the first external consumer of the media library, using a pinned AV2 decoder artifact. Obtain compatible fixtures and verify frame dimensions, sample checksums and delayed frames at EOF. Cover truncation, unsupported streams and cancellation. Record build inputs, source notices and fixture provenance independently of the local checkout.
2. 🔴 [Later] Add first-frame previews once the probe passes. Use separate limits for thumbnail and column sizes. Verify that changing files mid-decode cannot display the previous file’s frame.
3. 🔴 [Later] Introduce per-backend input and output capabilities before enabling a partial native conversion backend. Keep existing preset IDs and output semantics, including the H.264 and VP9 choices behind MP4 and WebM. Route a job by its input stream, requested output and options before writing. Keep FFmpeg available for jobs it already handles while native coverage grows.
4. 🔴 [Later] Verify native export one preset family at a time, including audio, timestamps, metadata, cancellation and existing output names. Select and test an AV2 encoder and muxer separately if AV2 output is requested.
5. ⭕️ [Pending] Confirm decoder packaging and playback on macOS and Windows once a pinned backend and compatible fixtures are available.

A future build that ships a decoder should acquire it from a declared, reproducible dependency and include the notices for that revision. The sample’s upstream licensing material can be recovered from its pinned tree. [COPYING](https://code.videolan.org/videolan/dav2d/-/blob/cf399e2418079b9901a70ec385ca2a9af699f74a/COPYING)

## JPEG XL images

- 🔴 [Later] Decode JPEG XL (`.jxl`) images in the native backend for the image viewer, thumbnails, column previews, the inspector and conversion input. Verify dimensions, transparency and color profiles with Linux fixtures first.
- 🔴 [Later] Add JPEG XL export to the existing conversion preset editor, file menu and inspector. Offer lossless and lossy modes. Reopen exported files and compare decoded pixels for lossless output before verifying both modes on macOS and Windows.
