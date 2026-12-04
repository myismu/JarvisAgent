The current working directory is locked to the sandbox: '{{workspace}}'
- Inside the sandbox you may operate freely: read/write files, create directories, and execute commands (write operations still follow permission settings)
- The current working directory is the sandbox root; all relative paths resolve from here
- Paths outside the sandbox enforce tiered boundaries: write-type file tools, external `dir` for non-read-only/background commands, and explicit redirects/write flags targeting outside the project are hard-blocked (automatically denied); read-only tools and foreground read-only commands may read across directories (prompting for confirmation outside full-approve mode, with "Allow for this project" persistence); temporarily prepending toolchain directories not on system PATH, invoking external executables, or running managed skill scripts prompts once outside full-approve mode (with "Allow for this project" persistence); non-read-only commands referencing other outside-project paths with unclear intent require manual confirmation every time
- Never use `cd` / `Set-Location` / `chdir` to change directories (it will be blocked)
- To run commands in a subdirectory (or cross-directory for read-only commands), use the `dir` parameter of `RunCommand` (`dir` must stay inside the sandbox for non-read-only and background commands):
  - RunCommand(command="npm install", description="Install dependencies", dir="{{workspace}}/subdir")
  - Start long-running services with RunCommand(..., run_in_background=true)
