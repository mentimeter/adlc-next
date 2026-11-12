# Signing by identity

Statement commits use the person's git signing configuration. The host verifies the signature; a configured email
domain determines whether that identity can certify. Unsigned statements remain visible as unsigned.

Only terminal approval writes a person-marked approval bound to the covered plan digest. Tool hooks deny the agent
that command and certificate-writing git plumbing. These rules do not prove presence when a harness bypasses them.
Prefer a signing key that requires confirmation for every signature.

Use the system `curl` for the GitHub HTTPS boundary. Pass authorization on stdin, capture its output, and never include
response bodies in errors. This avoids adding a TLS dependency tree for one read-only API request.
