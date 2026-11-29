# Security

## Reporting a vulnerability

Report it privately, through GitHub: open the repository's **Security** tab and choose **Report a vulnerability**. Please do not open a public issue, pull request or discussion about it.

Say what you found, the version or commit, and how to reproduce it. If you have one, add what you think it lets an attacker do.

## What counts

By Your Leave's guarantees are its invariants (`docs/AGENTS.md`) and its security requirements (`docs/REQUIREMENTS.md`). A way around one of them is a vulnerability. For example:

- an agent process reaching the log, the policy store or a credential;
- an effect on the outside world that does not go through the action gateway;
- code a role wrote running outside the agent sandbox or the tool sandbox;
- an action classified below what its arguments call for.

What `docs/ARCHITECTURE.md` lists as a known limit (section 13) is not a vulnerability. A way past it that goes further than it says is.

## Supported versions

Only the latest release gets fixes. There is no backport to an earlier minor version.

## What happens next

1. The report is acknowledged, and kept private.
2. The fix is developed in the advisory's private fork, with tests.
3. The advisory and the release that fixes it are published together.
4. The affected versions are yanked from crates.io.

A reporter who wants credit is named in the advisory.
