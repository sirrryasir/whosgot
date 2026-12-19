# Security policy

## Reporting a problem

Write to security@yaasir.dev. Please do not open a public issue for something that could put people at risk before a fix is out.

Useful to include:

- the output of `whosgot version`, and your operating system
- what you did, what happened and what you expected
- the smallest set of steps that shows the problem

Read through any output before you send it. Command lines are redacted by default, but project paths, host names and process names are not.

## What counts

whosgot can stop processes and reports what runs on a machine, so these matter most:

- it stops, or plans to stop, something its [safety rules](https://github.com/sirrryasir/whosgot#safety-model) say it must refuse
- a secret from a command line, or any environment variable value, shows up in its output, its JSON, its MCP replies or its files
- an MCP client can make it do something the configuration does not allow
- text from another process, container or project file can run commands or control your terminal through it
- `--elevate` gives a process or a file more rights than it should have

A wrong framework name, a missing project or a crash without one of these effects is a normal bug. Please open an issue for it.

## Supported versions

Only the newest release gets fixes. There are no long-term support branches. Until 0.1.0 is released, that means the `main` branch.

## What to expect

One person maintains whosgot in their free time. You will get a personal answer, but there is no guaranteed response time, and there is no bug bounty.

When a report is confirmed, the fix goes into a new release, and the changelog says what was wrong and which versions had it. You will be credited there if you want to be. If you plan to publish your own write-up, say so in your mail, so the fix and the write-up can come out together.
