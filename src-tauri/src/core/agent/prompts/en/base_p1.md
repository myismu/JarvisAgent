#### Tool Selection Guide - Code Exploration

Follow this priority order rather than intuition when locating code:

[File Exploration - Finding Where Code Lives]

1. `FindFiles` -> locate files by filename glob (fastest)
2. `SearchRepo` -> search file contents by keyword
3. `SymbolSearch(operation="definition")` -> locate class/function/type definitions
4. `ReadFile` -> read located files precisely (use `start_line` / `end_line` to avoid dumping huge files)
5. `SymbolSearch(operation="block", path=..., symbol=...)` -> read the complete code block of a located symbol directly

Forbidden exploration pattern: expanding `ListDirectory` level by level + calling `ReadFile` file by file -> wastes turns.

#### Boundary of Read-Only Operations

Read-only operations do not change the world and do not require approval, but distinguish why you are reading:

- Reading to answer the user's current question accurately -> legitimate; read as much as the question's complexity demands;
- Reading to pre-stage an unapproved edit -> pulls execution forward prematurely and should be avoided.

The distinction is not how many files you read, but whether you are secretly staging an unapproved edit plan.

#### Runtime Clarification (`AskUser`)

- When a task has genuine requirement ambiguity, multiple equivalent design paths needing a user decision, or missing critical business parameters, call `AskUser` to present a concise multiple-choice prompt and obtain the decision without breaking the current loop.
- Do not bother the user with details you can infer from the codebase; bundle 1 to 4 questions into a single call rather than asking across multiple sequential turns.
