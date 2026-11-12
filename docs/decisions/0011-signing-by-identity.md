# Signing by identity

Statement commits use the person's git signing configuration. The host verifies the signature; a configured email
domain determines whether that identity can certify. Unsigned statements remain visible as unsigned.

Terminal approval writes a person-marked approval bound to the covered plan digest, only while `plan-approval` is
open. In every step, tool hooks make a best-effort check of direct approval commands and certificate-writing git
commands, including supported wrappers. In `questions` and `plan-approval`, shell calls may run only programs from
the read-only list or git with a read-only subcommand, not test runners, package runners or scripts.

The terminal check is not a security boundary. A process the agent started earlier in a build step, in the background,
or outside a run can drive approval through a pty. Only a signing key that requires a person's touch or passphrase
for each signature stops that attack. The host cannot check that property. These rules do not cover every form of
command indirection or a harness that bypasses its tool hook.

`verify --chain` reads signing settings from the working tree. It checks links and identities, but does not yet require
a person approval with the current covered-text digest. The full gate is issue #12. A produced report exits zero in
warn; enforce exits one unless certified. Errors that prevent a report exit one in either mode and name the next action.

Use the system `curl` for the GitHub HTTPS boundary. Pass authorization on stdin, capture its output, and never include
response bodies in errors. This avoids adding a TLS dependency tree for one read-only API request.
