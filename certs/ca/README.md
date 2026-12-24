# Own CA certificates

Put the CA certificates that the devcontainer has to trust here, for example the one of your registry mirror: one PEM
certificate per file, named `*.crt`. Never put a private key in this repository. `task validate -- certs` checks the files.

The container image of somfy2mqtt does not get these. It trusts the CAs of Debian; mount your own over
`/etc/ssl/certs/ca-certificates.crt` when an OpenTelemetry collector needs another one.
