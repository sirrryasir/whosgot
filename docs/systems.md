# Systems and limits

Run `whosgot doctor` first when something looks wrong. It lists what whosgot can read here and what it cannot.

## Missing details

Systems hide some details of programs that belong to other users. whosgot then shows the port, marks the row `limited` and leaves the unknown parts empty. Press `e` in the terminal screen, or add `--elevate` to a command, to see more.

## Containers

whosgot asks Docker and Podman which container published a port, so you see `web (container)` and not `docker-proxy`. If it cannot reach the engine, `doctor` says why. Extra sockets go under `[containers]` in the [settings](settings.md).

## WSL

Inside WSL2, the header shows the distribution, for example `WSL2 (Ubuntu)`.

- In NAT mode, a port bound to every address can be reached from Windows but not from your network. whosgot shows it as reachable from this computer only.
- In mirrored mode, the Windows network applies and whosgot says so.
- `whosgot open` uses your Windows browser.
- On the Windows side, forwarded ports appear as `WSL port forward`. Stop them inside WSL.

WSL1 works in most cases, with fewer details.

## macOS

The system does not say when a connection last carried data, so "idle" is less exact than on Linux. The programs are not signed. [Install](install.md#if-your-system-warns-about-the-download) explains the warning.

## Windows

whosgot asks a program to close before it uses force. Some background programs have no way to be asked, and whosgot tells you when it skips that step.

## FreeBSD

whosgot builds from source and lists ports there. It refuses every stop.

## Your privacy

- whosgot makes no network calls, apart from the local Docker or Podman socket. With `wait --http`, `who --probe` or `p` in the screen it also asks the port you named.
- It never shows or stores the values of environment variables.
- Tokens and passwords in command lines are hidden unless you pass `--no-redact`.
- What it has seen stays on your computer, in the folder that `whosgot config path` prints.

## Something is wrong

[Open an issue](https://github.com/sirrryasir/whosgot/issues) and add the output of `whosgot version` and `whosgot doctor`. For a security problem, follow [SECURITY.md](https://github.com/sirrryasir/whosgot/blob/main/SECURITY.md).
