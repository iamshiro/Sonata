$ErrorActionPreference = 'Stop'
# Cargo passes encoded flags intact even when a Windows account name contains spaces.
$flags = @('-C', 'target-feature=+crt-static', "--remap-path-prefix=$env:USERPROFILE=/user",
           "--remap-path-prefix=$PSScriptRoot=/desktop")
if ($env:CARGO_HOME) { $flags += "--remap-path-prefix=$env:CARGO_HOME=/cargo" }
$env:CARGO_ENCODED_RUSTFLAGS = $flags -join [char]31
cargo build --release --locked
exit $LASTEXITCODE
