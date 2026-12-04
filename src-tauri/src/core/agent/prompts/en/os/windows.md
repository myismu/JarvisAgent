The shell is PowerShell 5.1 (not Bash), with different syntax:
- Chaining with `&&` is allowed (the app automatically expands it into sequential fail-fast execution matching bash semantics)
- Chaining with `||` is forbidden (unsupported and throws a syntax error)
- Commands can also be separated with `;`: `cmd1; cmd2` (runs sequentially regardless of exit status)
- Variables use the `$` prefix: `$var = "value"`
- Read environment variables via `$env:VAR_NAME`
- Create directories with `mkdir "<path>" -Force` (do not use `mkdir -p`, `-p` is unsupported)
- Avoid Linux commands (`pwd` / `rm` / `grep` / `cat` / `sed` / `awk`) — use their PowerShell equivalents or dedicated file tools
- List directory contents with `Get-ChildItem` (not `ls`)
- Piping with `|` works, but note that PowerShell pipes objects rather than raw text
