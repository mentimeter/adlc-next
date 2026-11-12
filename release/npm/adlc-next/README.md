# adlc-next

Take a code change from request to reviewed pull request.

```sh
npm install -g @mentimeter/adlc-next
adlc-next --version
adlc-next --help
```

Requires Node.js 24 or later. Supports macOS and Linux on arm64 and x64.
Keep npm optional dependencies enabled: they supply the binary for your platform.
The Linux binaries are static musl builds and do not require a particular libc.

## OpenCode adapter

Reserved for the OpenCode shim in issue #13. This package currently supplies only the binary launcher.

Source and license: <https://github.com/mentimeter/adlc-next> (MIT).
