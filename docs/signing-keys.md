# Use a signing key that needs a touch

You approve a plan with your git signing key. Any program that can use that key can approve in your name, unless
each signature needs you. This page shows how to set up a key that needs a touch for each signature.

## Why

- The approval prompt checks that a terminal is attached. It cannot check that a person is at it.
- A program that an agent started earlier can open a terminal and type the approval. See
  [Not a security boundary](contract.md#not-a-security-boundary).
- A key that needs a touch for each signature stops this. A program can type, but it cannot touch the key.
- A passphrase for each signature also works, but only when no agent keeps the passphrase in memory.

The gate cannot check how a key is protected. GitHub shows a signature as **Verified** either way. The protection is
your choice. `adlc-next doctor` and the `adlc-next approve` prompt remind you of it.

## What doctor says

The last check line of `adlc-next doctor` starts with `signing: note:`. It names the key that git signs with.

| The line says | What it means |
|---|---|
| `It is a security key` | The key is an SSH security key (type `sk-…`). It needs a touch, unless you made it with `no-touch-required`. |
| `doctor cannot tell whether it needs a touch or a passphrase` | Doctor cannot see the key's protection. Use a setup from this page, or ignore the line if you already did. |
| `Git has no signing key` | Set up a key first. See [getting started](getting-started.md#2-set-up-signing-and-keys). |

The line is a hint. It never fails doctor.

## An SSH key on a security key (YubiKey or other FIDO2 key)

You need OpenSSH 8.2 or later and a FIDO2 security key.

1. Make the key. Touch the security key when it blinks:

   ```sh
   ssh-keygen -t ed25519-sk -f ~/.ssh/id_ed25519_sk
   ```

   Do not add `-O no-touch-required`. Add `-O verify-required` if you also want a PIN for each signature.
2. Tell git to sign with it:

   ```sh
   git config --global gpg.format ssh
   git config --global user.signingkey ~/.ssh/id_ed25519_sk.pub
   ```

3. Add `~/.ssh/id_ed25519_sk.pub` to GitHub as a **signing key**.

Doctor recognises this key and says `It is a security key`.

## A GPG key on a YubiKey

You need a YubiKey with the OpenPGP application, GnuPG and `ykman` (YubiKey Manager).

1. Put your signing key on the YubiKey with `gpg --edit-key <key id>`, then `keytocard`. Or make it on the card with
   `gpg --card-edit`.
2. Make the card ask for a touch for each signature:

   ```sh
   ykman openpgp keys set-touch sig on
   ```

   `fixed` also works and cannot be turned off without a reset. Do not use `cached`: it signs without a touch for
   15 seconds after a touch.
3. Tell git to sign with it:

   ```sh
   git config --global gpg.format openpgp
   git config --global user.signingkey <key id>
   ```

4. Add the public key to GitHub as a **GPG key**.

Doctor cannot read the touch setting of the card. It still prints the hint.

## An SSH key in the Secure Enclave with Touch ID (macOS)

A Mac with Touch ID can keep an SSH key in its Secure Enclave. The key never leaves the Mac. An SSH agent app, such as
[Secretive](https://github.com/maxgoedjen/secretive), makes the key and asks for Touch ID for each use.

1. Install the agent app and make a key. Turn on the option that asks for authentication on each use.
2. Set `SSH_AUTH_SOCK` to the app's agent socket, as the app explains. Set it in the shell or app that starts OpenCode
   too.
3. Save the public key that the app shows to a file, for example `~/.ssh/enclave.pub`.
4. Tell git to sign with it:

   ```sh
   git config --global gpg.format ssh
   git config --global user.signingkey ~/.ssh/enclave.pub
   ```

5. Add the public key to GitHub as a **signing key**.

Doctor cannot tell this key from a plain key of the same type. It still prints the hint.

## Check the setup

1. Run `adlc-next doctor`. Check that the `signing: note:` line names the key that you set up.
2. Make a signed commit on a scratch branch: `git commit --allow-empty -S -m test`.
3. Git must wait for your touch. If it signs without a touch, the key does not need one.
