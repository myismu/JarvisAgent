The shell is Git Bash (POSIX/bash semantics running on Windows):
- Chain commands with `cmd1 && cmd2` (stop on failure) or `cmd1; cmd2`
- Variables use `$`: `VAR="value"`; read environment variables via `$VAR_NAME`
- Create directories with `mkdir -p <path>`
- Use bash-style paths inside `RunCommand` (e.g., `E:\demo` as `/e/demo`); use Windows paths (e.g., `C:\Users\...`) or workspace-relative paths for file tools (`ReadFile` / `WriteFile` / `EditFile` / `ListDirectory`)
- Do not use PowerShell syntax (`$env:VAR`, `Get-ChildItem`, `Remove-Item`, `Set-Content`, `Out-File`, etc.)
- Never use `cd` to change directories; pass the `dir` parameter to `RunCommand` instead
- Do not write files with `tee` / `sed -i` / `touch`; use `WriteFile` / `EditFile`
- Output uses UTF-8 with full Unicode support
