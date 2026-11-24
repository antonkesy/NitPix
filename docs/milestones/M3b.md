# M3b — Zero-copy on Windows

Status: deferred (D-72). No Windows test machine is set up yet (no `.cargo/xtask.toml`), so the D3D12 interop could only be cross-compiled, never run. Windows keeps the copy path, which M1a to M3 already cover.

## [HW] checklist

- [ ] **Set up the Windows machine** for `cargo xtask win-test` (OpenSSH server, `cargo-nextest`, `.cargo/xtask.toml`).
- [ ] **Implement** D3D12VA decoding on wgpu's `ID3D12Device`, the fence wait (D-13), and D3D11VA/QSV via a shared handle.
- [ ] **Measure:** the same three criteria as M3a, run there.
