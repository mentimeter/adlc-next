# Signing by identity

Statement commits use the person's git signing configuration. The host verifies the signature; a configured email
domain determines whether that identity can certify. Unsigned statements remain visible as unsigned.

Terminal approval writes a person-marked approval bound to the covered plan digest, only while `plan-approval` is
open. In every step, tool hooks make a best-effort check of direct approval commands and certificate-writing git
commands, including supported wrappers. In `questions` and `plan-approval`, shell calls may run only programs from
the read-only list, with no git, no leading `NAME=value` assignments, and a working directory that resolves to the
repository root. Read tools replace git inspection because git can run configured helpers. Test runners, package
runners and scripts are denied.

The terminal check is not a security boundary. A process the agent started earlier in a build step, in the background,
or outside a run can drive approval through a pty. Only a signing key that requires a person's touch or passphrase
for each signature stops that attack. The host cannot check that property. These rules do not cover every form of
command indirection or a harness that bypasses its tool hook.

Issue #48 closes the forms that one tool call shows: eval, inline code, pipes into code runners, variables, program
name variants, git ref writers, config indirection and missed wrapper options. Planning steps allow only known tools.
Unknown tools have their command-like arguments checked in every step. Argv arrays stay one command so a printed
literal is not treated as code; a tool that executes each argv element separately remains a recorded limit.
The validated review of PR #128 narrows the checks to avoid treating build-script options as inline-code flags, or
script arguments as code. The write-then-run check requires a redirect or tee to the same literal script filename.
Pipe stdin follows nested shell text and compound bodies, matching every leading group opener with its closer.
Process-substitution script operands and read redirects remain hidden code. Inline option values belong to each
program's table, not a whole interpreter family. Script code options can follow its output file, and env split text
is checked with the remaining operands. The write-then-run check includes a runner's stdin file and folds repeated
slashes and dot components. Known literal variable programs are checked without blocking ordinary compiler or test
commands; unreadable program denials use hidden-code advice. Quoting does not disable builtin or time wrappers.
Hidden code and excessive nesting name a next action rather
than claiming that reserved signing text was found. LSP-prefixed tools keep their read mapping, but not an exemption
from command-argument checks, because the adapter does not enumerate their names.

`hash-object -w` is denied for commit or tag objects (and `--literally`), not ordinary blobs: a loose blob cannot publish
a certificate, and ref writers are checked separately. Inline interpreter code is checked for reserved text, not parsed.
A deny list of process calls is still bypassed by reflection or built names, while it denies ordinary one-liners.
The recorded limits also cover inline code that reads stdin, names built by substitution, mirror refspecs configured
for later fetches, unlisted interpreters and tool argument names outside the command-key map. Their pinning vectors
and the full list are in [contract section 8](../contract.md#8-the-adapter).
That section also records the accepted script-heredoc over-denial, external time option gaps, and the remaining fish,
shell `-c` and deno eval flag gaps. Those low findings are recorded, not changed.

If `.adlc/config.json` cannot be parsed as JSON, `approve`, the run's closing statement and the approval check treat
signing as `git` mode and warn on stderr, naming the file and error. A parsed but invalid `signing` section is refused.
`verify` refuses an unparsable file; the full gate reads the protected base branch's config.

`verify --chain` reads signing settings from the working tree. It checks links and identities, but does not yet require
a person approval with the current covered-text digest. The full gate is issue #12. A produced report exits zero in
warn; enforce exits one unless certified. Errors that prevent a report exit one in either mode and name the next action.

Use the system `curl` for the GitHub HTTPS boundary. Pass authorization on stdin, capture its output, and never include
response bodies in errors. This avoids adding a TLS dependency tree for one read-only API request.
Curl is found through the trusted-program lookup, outside the checkout and, on Unix, with ownership and write-access checks.

The limits that need runtime knowledge — earlier processes, open ptys and multiplexer sessions, files and configuration
written earlier — are listed in [contract section 8](../contract.md#8-the-adapter). A signing key that needs a touch or a
passphrase for each signature is the only close for them.
