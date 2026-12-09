cargo deny --locked --all-features \
  --target x86_64-unknown-linux-gnu \
  --target x86_64-pc-windows-msvc \
  --target aarch64-apple-darwin \
  check licenses

