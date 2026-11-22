# adlc-next

Take a code change from request to reviewed pull request.

```sh
npm install -g @mentimeter/adlc-next
adlc-next --version
adlc-next --help
```

Requires Node.js 24 or later. Supports macOS arm64 and Linux arm64/x64. Intel Macs are not supported.
On Apple silicon, use arm64 Node rather than x64 Node under Rosetta.
Keep npm optional dependencies enabled: they supply the binary for your platform.
The Linux binaries are static musl builds and do not require a particular libc.

## OpenCode adapter

This package supplies only the binary launcher. Run `adlc-next doctor` to install the OpenCode plugin.

To update, run `npm install -g @mentimeter/adlc-next` again, then `adlc-next doctor`. `adlc-next update` does not
replace an npm install; it names this command instead.

Source and license: <https://github.com/mentimeter/adlc-next> (MIT).
