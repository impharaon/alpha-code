---
description: Prepare and verify a release deployment for the named target.
argument-hint: <environment> [tag]
allowed-tools: Read, Bash(git status), Bash(git tag:*)
disable-model-invocation: true
---
Verify clean git state and prepare release notes for: $ARGUMENTS
