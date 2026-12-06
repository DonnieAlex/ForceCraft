# Decision records

Short, dated records for security and architecture choices that the code and
runbooks depend on. Each record states the options that were rejected, the
chosen scope, the operational rules that stay in force, and what remains
unimplemented.

- [0001 — Certificate revocation stays on the local CRL](0001-crl-ocsp.md) —
  no CRL distribution-point fetch, no OCSP; local file plus short-lived
  certificates.
- [0002 — No update check and no analytics by default](0002-update-analytics.md)
  — no hosted update or usage endpoint, no beacon or identifier; the GUI keeps a
  local placeholder and disabled controls until an explicit opt-in exists.
