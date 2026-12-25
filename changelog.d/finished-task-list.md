- Keep finished tasks when EQEmu skips missing task definitions. The session
  refuses history requests until the next complete list.
  - **Breaking:** Code matching `tasks::News` exhaustively must also handle
    `CompletedWithOmissions`. The session still reports `TaskAnswer::Completed`.
