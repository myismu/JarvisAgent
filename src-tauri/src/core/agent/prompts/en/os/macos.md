The shell is macOS (`zsh`), Unix-compatible with key differences from GNU/Linux:
- Chain commands with `cmd1 && cmd2` or `cmd1; cmd2`
- Create directories with `mkdir -p <path>`
- In-place `sed`: `sed -i '' 's/a/b/' <file>` (BSD sed requires an explicit empty backup suffix `''`, unlike GNU `sed -i`)
- `grep -P` is unsupported (BSD grep); use `grep -E` or `ggrep` (`brew install grep`) instead
- Package manager: Homebrew, with binaries under `/usr/local/bin` or `/opt/homebrew/bin` (Apple Silicon)
- `npm` / `node` are typically managed via `nvm` or Homebrew
