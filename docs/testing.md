# Testing

Tests never use real logins, agents or the network. Read the topic your change touches.

- [Test levels](testing/levels.md): the table of unit, agent, interaction, visual, smoke and update tests and where each runs; read it first to pick the level of a new test.
- [Model calls](testing/model-calls.md): testing code that calls a language model.
- [Pressing keys](testing/keys.md): how tests press keys.

## Kit window tests

[Kit window tests](testing/kit-windows.md): `#[gpui_kit::test]` tests that open the real window; for any view or interaction test.

## Agent recordings

[Agent recordings](testing/agent-recordings.md): recording a real session, replaying it with `fake-agent --replay`, the recorded end-to-end sessions; for agent protocol work.

- [The fake agent](testing/fake-agent.md): protocol versions, flags and prompts of `fake-agent`; when a test needs the agent to behave in some way.
- [Agent tests](testing/agent-tests.md): the `gargouille-agent` suites (v1/v2, background work, sign-in, in-process and process tests).
- [Engine tests](testing/engine-tests.md): sessions through the engine, the items a session is given, the store and background work.
- [Sessions working in git](testing/git-tests.md): worktrees, tokens, snapshots, pushing and pull requests against real git.
- [Visual tests](testing/visual.md): goldens, changing a component, running the visual tests locally.
