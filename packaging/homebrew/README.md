# Homebrew

`xenith.rb` is the Homebrew formula. Homebrew installs third-party formulas
from a tap: a GitHub repository named `homebrew-<name>` with the formula under
`Formula/`.

## Publishing the tap

1. Create the repository `jhayonline/homebrew-xenith`.
2. Copy `xenith.rb` into it as `Formula/xenith.rb` and push.
3. Users then install with:

   ```sh
   brew install --HEAD jhayonline/xenith/xenith
   ```

## Releases

`--HEAD` builds the latest `main`. For a pinned release, tag the Xenith
repository (for example `v0.1.0`), then in the formula uncomment `url` and set
`sha256` to the archive's checksum:

```sh
curl -sL https://github.com/jhayonline/xenith/archive/refs/tags/v0.1.0.tar.gz | shasum -a 256
```

With a `url`, `brew install jhayonline/xenith/xenith` works without `--HEAD`,
and another formula or cask can declare `depends_on "jhayonline/xenith/xenith"`.

## Checking the formula locally

```sh
brew install --build-from-source --HEAD ./packaging/homebrew/xenith.rb
brew test xenith
xenith doctor
```
