# Security Policy

## Reporting a vulnerability

Please report a vulnerability privately, not in a public issue, pull request or discussion:
[report a vulnerability](https://github.com/longbridge/nsh/security/advisories/new). Only you and the
maintainers can read the report.

Include what you can of:

- the NSH version or commit, and the platforms you saw it on
- who can trigger it: a web page, a file or image, a server, another app on the device, an app's own code
- what they gain from it
- the smallest `App.tsx`, file or steps that show it

If you already opened a public issue for something not fixed yet, leave out further details and send them in a
private report that links the issue.

## What to report here

- Data from outside the app (a page, document, image, message, server or another process) that runs code, reads or
  changes what it should not, or gets around a limit the app set
- Memory-safety faults in NSH, whatever triggers them
- Updates, packages or connections accepted without the checks the documentation describes
- A problem in how NSH itself is built, released or installed

What the author of an app can already do on purpose in the app's own code, `nsh.json` or build is not a
vulnerability. Report a crash or a wrong result without a security effect as a
[bug](https://github.com/longbridge/nsh/issues/new/choose).
