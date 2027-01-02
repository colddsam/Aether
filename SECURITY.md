# Security Policy

## Supported Versions

Security fixes are provided for the latest release on the `main` branch.

| Version | Supported |
| --- | --- |
| `0.7.x` | Yes |
| `< 0.7.0` | No |

## Reporting a Vulnerability

Please **do not** report security vulnerabilities through public GitHub issues.

Instead, report them privately using one of the following channels:

1. **GitHub Security Advisories (Preferred):** Open a private vulnerability report at
   `https://github.com/colddsam/Aether/security/advisories/new`.
2. **Direct Contact:** If you cannot use GitHub Security Advisories, contact the repository
   maintainer (`@colddsam`) through GitHub.

Please include as much of the following as possible:

- A clear description of the vulnerability and potential impact.
- Affected crate(s), binary (`aether_editor`, `aether_runtime`, `aether`), or workflow.
- Minimal reproduction steps, proof-of-concept scene/script, or crash trace.
- Your OS, architecture, and Rust toolchain version.

We aim to acknowledge reports within **72 hours** and provide a remediation timeline once the
issue is reproduced.

## Security Architecture & Operational Notes

When running Aether Engine or exporting games, keep the following boundaries in mind:

- **MCP Server (`--mcp-http` / `--mcp-stdio`):**
  - HTTP transport is **disabled by default**. When enabled with `--mcp-http`, it binds strictly
    to `127.0.0.1` (loopback only) and rejects requests containing an `Origin` header (`403
    Forbidden`) to prevent browser-based CSRF and DNS-rebinding attacks.
  - Any local process on your machine can connect to the local MCP port while `--mcp-http` is
    active. Do not expose port `7878` to external networks or reverse proxies without strong
    authentication.
- **Untrusted Scenes, Scripts, and Assets:**
  - `.aether` scenes may contain Rhai scripts, asset references, and Gaussian splat data. Only open
    scenes and run Play-in-Editor or `aether test` on projects from trusted sources.
  - Files of other 3D programs are read by code without `unsafe` blocks of its own, with limits on size, nesting
    and total work. References to other files are only followed inside the folder of the file. The
    readers are tested with damaged and hostile files, but not fuzzed.
  - `asset_import` lets a connected agent read 3D files anywhere on this computer, by the ends of
    their names. `asset_export` writes only into the `exports` folder of the saved scene.
- **Link with Blender and Unity (`File > Blender link…`, `--blender-link`):**
  - Off by default. When on, it binds strictly to `127.0.0.1`, normally port `7879`. Each request
    needs a random key that is new at every start; requests with an `Origin` or a foreign `Host`
    header are refused, and so are packages over 1 GiB.
  - The key and the port are in `blender-link.json` in your user folder, which only your account can
    read. Any program that runs as you can read it too, and could then read and change the open scene.
- **Connectors for Unity and Unreal:** they only talk to this computer, and never run code that comes in
  files. The one for Unreal writes and reads only in `Saved/Aether` of the project, and imports by itself
  only if you turn that on. Besides, it keeps what was agreed in `Content/Aether/.state`.
- **Scripts and sounds in packages:** scripts that come through a link or a file are named in the report,
  and only run once you play the scene. They have the same limits as all scripts. Unity and Unreal keep
  them as text and never run them. Sounds have to be `.wav` or `.ogg`, and names never become paths.
- **Linked files:**
  - Scenes remember where linked files are. Aether never looks for them on network paths, and only
    reads files by itself if they are in the folder of the scene. All others need a click, or an agent
    that calls `asset_reimport`.
  - `.blend` files are opened by Blender itself, with `--disable-autoexec`, and only by the program that you
    chose. Neither scenes nor agents can choose it. Blender reads such files with its own code, so
    only link files from sources that you trust.
- **Exported Builds & Signing Keys:**
  - Android `.apk` and `.aab` builds are signed with a key of your own, which the first export creates in your
    user folder (see the README). Keep a private copy, and never share it: whoever has it can
    publish updates of your apps. Never commit it, other keystores (`.jks`,
    `.keystore`), Apple signing certificates (`.p12`, `.pem`), or `.env` files to version control.
- **Downloaded Tools (`aether_setup`):**
  - Tools for virtual devices come from their official places over HTTPS, and are only installed if
    they match a checksum that is part of the program.
- **Virtual Device & VM Test Harness (`aether_vm`):**
  - QEMU, Android Emulator, and Playwright runners execute exported game builds locally. Run them
    only against code and scenes you trust.
- **Unsafe Code:**
  - `unsafe` blocks are restricted to narrow OS/FFI boundaries (e.g., `aether_platform` process
    management and memory-mapped I/O, Android system property queries, and test allocators).
