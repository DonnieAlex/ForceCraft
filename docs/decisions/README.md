# Decision records

Short, dated records for security and architecture choices that the code and
runbooks depend on. Each record states the options that were rejected, the
chosen scope, the operational rules that stay in force, and what remains
unimplemented.

- [0001 — Certificate revocation stays on the local CRL](0001-crl-ocsp.md) —
  no CRL distribution-point fetch, no OCSP; local file plus short-lived
  certificates.
