# Local Veyra credential (nested session)

This is an opt-in password specifically for Veyra. It is **not** the Linux
account password, a PAM login, a host lock screen, or protection against an
actor who can read/modify files or processes of the same host UID. The main OS
is not locked. There is no default password and no automated host credential
collection.

To enroll from a local terminal, run the same installed or built compositor:

```sh
./target/debug/veyra-compositor --setup-auth
```

Enter and repeat a new independent 12–64 character Veyra passphrase directly in
that terminal. Echo is disabled; the utility does not accept password arguments,
environment variables or stdin pipes. Use a passphrase directly typeable with
the selected XKB keyboard layout, including ordinary spaces if desired.
Nonprinting/control characters are rejected; the nested implementation does
not provide an IME or a compose/password paste path. Do not reuse a host or
website password.

Enrollment creates the credential atomically with no overwrite. It lives in
`$XDG_CONFIG_HOME/veyra/auth/password.v1` (fallback
`$HOME/.config/veyra/auth/password.v1`). The dedicated directory must be
owned by the current UID and 0700, the verifier a regular owner-only 0600
single-link file. No plaintext is stored. The versioned file holds a random
16-byte salt and a 32-byte scrypt verifier using OpenSSL, with fixed
N=2^17, r=8, p=1 parameters; verification uses a constant-time comparison.
The runtime has no reset or password-overwrite action. Corrupt/unsafe/missing
verifier inside an existing auth directory fails closed rather than offering
a demo bypass. A missing auth directory is the explicitly marked demo mode.

Restart the nested Veyra session after enrollment; the first screen is now
Login, rather than the desktop. Lock, Sleep/wake and Logout/Login all require
the same Veyra password. The field is masked and accepts typing and Backspace;
fresh Enter followed by release or the primary action submits. A bounded
worker verifies asynchronously; failed attempts impose increasing waits
(1, 2, 4, 8, 16 and 32 seconds, capped at 32), in memory for the running
nested session. Loss of host focus discards the input and invalidates pending
authorization; a late successful result cannot unlock. Existing in-flight
clipboard transfers or a hostile host may still access their own resources.
Do not expose this demo desktop as a multi-user or host-level security boundary.
