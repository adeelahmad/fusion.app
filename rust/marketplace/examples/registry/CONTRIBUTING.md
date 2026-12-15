# Contributing

The easy way is Fusion's **Publish…** button: it builds the bundle, checks it and opens the pull request.

To do it by hand:

1. Fork this repository.
2. Add `plugins/<id>/` or `workflows/<id>/` (see the examples here).
3. Run `fusion market check .` in your copy. It finds what an install would refuse.
4. Open a pull request. The **Check** action runs the same check.

## What gets merged

- It does what its description says, and the description is plain English.
- It asks for no more than it needs: only the hosts it calls, programs only when there's no other way.
- No secrets, keys or personal data in any file. Settings marked `type: secret` are filled in on each computer.
- A new version has a higher `version` than the one here.
- Files are at most 10 MiB each, and 50 MiB for one item.

A WebAssembly plugin also needs its source, so a reviewer can rebuild the `.wasm`.
