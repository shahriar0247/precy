# Security policy

Precy can capture input, inject events, transfer files, and stream a desktop. Security reports are welcome.

## Reporting a vulnerability

Use [GitHub private vulnerability reporting](https://github.com/shahriar0247/precy/security/advisories/new) when available. If that option is unavailable, contact the maintainer through [their GitHub profile](https://github.com/shahriar0247) to arrange a private reporting channel before sharing exploit details.

Include the affected commit, operating systems, prerequisites, impact, and a minimal reproduction using generated test data. Do not send passwords, pairing keys, real keystrokes, clipboard data, personal files, or unredacted desktop recordings.

There is no published response-time commitment or security audit certification. Until stable releases exist, fixes target the current development branch; older development snapshots do not have a separate maintenance guarantee.

## Trust model and practical limits

- Pair computers only on a network you trust. Anyone holding the shared pairing key is a trusted peer; Precy does not yet provide per-device identity certificates.
- Input, files, and video are authenticated and encrypted. Discovery metadata such as computer names and display dimensions is advertised on the LAN.
- Do not expose the input, file, video, or local control endpoints to the public Internet.
- The local control endpoint is authenticated and its endpoint file is private to the user. Processes running as that user can access local credentials and control the app.
- OS privacy grants remain necessary. A remote viewer cannot enable a stopped display share; the source computer must enable it explicitly.
- Saved recordings are local, unencrypted files. Choose a suitable destination and protect them like other desktop recordings.
- Logs intentionally exclude input, clipboard, pairing-secret, and file contents. Review diagnostic exports and screenshots for identifying metadata before publishing them.

See [the verification record](VERIFICATION.md) for tested behavior and open validation gaps. Encryption is not a substitute for OS account security or endpoint security.
