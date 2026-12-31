# Security policy

## Reporting a vulnerability

Report security problems privately: open this repository's **Security and quality** tab on GitHub and choose **Report a vulnerability**. Don't open a public issue for a vulnerability.

Include what you did, what happened, the versions of VMStudio, smolvm and Windows, and anything needed to reproduce it. Leave out tokens, passwords and other private data. This is a small project, so we can't promise a response time.

## Supported versions

Only the latest release is supported.

## What VMStudio is responsible for

VMStudio is a GUI that runs smolvm with the rights of the signed-in Windows user. It is responsible for:

- passing exactly the settings you chose to smolvm, without running anything else
- checking a VM's name and current state just before each operation, instead of relying on what the screen shows
- showing the network settings that smolvm reports
- keeping image names, command lines and smolvm output out of its operation log

Please report anything that breaks these.

## What VMStudio doesn't protect against

- **Other programs running as the same Windows user.** They can use smolvm and read VMStudio's files directly.
- **Changes made outside VMStudio at the same moment.** smolvm identifies a VM only by name. If another program starts or replaces a VM between VMStudio's check and the operation, the operation can affect the changed VM.
- **Escapes from a VM.** Isolation is provided by smolvm and the Windows Hypervisor Platform. Report problems in smolvm to the [smolvm project](https://github.com/smol-machines/smolvm).
- **A fake smolvm.exe.** VMStudio runs the executable you select. Download it from the official releases.
- **Data leaving through a destination you allowed.** Any program in the VM can send data to an allowed host. smolvm limits destinations by host name, not by what is sent.
- **Your local network, when network access is unrestricted.** Private addresses are blocked only when you allow selected destinations. That block was tested against the host's own IPv4 address, not against other devices or IPv6.
- **Logins stored inside a VM.** Programs in the VM can read them. They also remain in checkpoints and branches made after you signed in. Turning off a destination doesn't sign you out or revoke a token.
- **Running out of memory or disk space on the host.** Each VM has limits, but VMStudio doesn't limit the total.
