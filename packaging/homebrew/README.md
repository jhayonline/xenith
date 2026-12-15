# Homebrew

`xenith.rb` is the Homebrew formula. It is published in the tap
[jhayonline/homebrew-xenith](https://github.com/jhayonline/homebrew-xenith) as
`Formula/xenith.rb`, so users install with:

```sh
brew install jhayonline/xenith/xenith
```

`brew install --HEAD jhayonline/xenith/xenith` builds the latest `main`.

## Releasing a new version

1. Tag the release on `main` and push the tag, for example `v0.3.0`.
2. Create the GitHub release for that tag.
3. In `xenith.rb`, point `url` at the new tag's archive and set `sha256`:

   ```sh
   curl -sL https://github.com/jhayonline/xenith/archive/refs/tags/v0.3.0.tar.gz | shasum -a 256
   ```

4. Commit that here, and copy the file to `Formula/xenith.rb` in the tap.

Before tagging, check that the release builds the way Homebrew builds it:

```sh
cargo install --locked --root /tmp/xenith-check --path .
/tmp/xenith-check/bin/xenith doctor
```
