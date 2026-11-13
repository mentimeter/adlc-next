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

Tools outside the known shell/read/write mappings are a known gap to file as a follow-up. Other deferred forms are
`eval`, piping into `sh`, `python -c`, `$VAR` indirection, `git notes --ref`, `hash-object -w`, direct `.git/refs` writes,
and background processes from earlier steps. This change does not attempt those forms or unknown-tool handling.

If `.adlc/config.json` cannot be parsed as JSON, `approve`, the run's closing statement and the approval check treat
signing as `git` mode and warn on stderr, naming the file and error. A parsed but invalid `signing` section is refused.
`verify` refuses an unparsable file; the full gate reads the protected base branch's config.

`verify --chain` reads signing settings from the working tree. It checks links and identities, but does not yet require
a person approval with the current covered-text digest. The full gate is issue #12. A produced report exits zero in
warn; enforce exits one unless certified. Errors that prevent a report exit one in either mode and name the next action.

Use the system `curl` for the GitHub HTTPS boundary. Pass authorization on stdin, capture its output, and never include
response bodies in errors. This avoids adding a TLS dependency tree for one read-only API request.
Curl is found through the trusted-program lookup, outside the checkout and, on Unix, with ownership and write-access checks.
