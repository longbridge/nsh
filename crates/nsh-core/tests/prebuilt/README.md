# Kept prebuilt libraries

`abi-<n>/` holds the prebuilt library of the nshm in `src/`, made by `nsh package --target macos` of a release whose calling convention
(`nsh_core::element::prebuilt::ABI`) was `n`. Published nshm bring such libraries and are not made again for each nsh, so
`libraries_of_earlier_releases_still_run` runs every one from `OLDEST` to `ABI`.

Never make one again for a convention that was released. To add one after raising `ABI`, copy this directory out of the
repository, run `nsh package --target macos` in it, then put `prebuilt/macos/library.json` and the output of
`gzip -9n < prebuilt/macos/library.o > library.o.gz` in a new `abi-<n>/`.
