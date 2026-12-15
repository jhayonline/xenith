# Homebrew formula for Xenith. It lives in a tap, the GitHub repository
# jhayonline/homebrew-xenith, as Formula/xenith.rb; see README.md here.
class Xenith < Formula
  desc "Strictly typed compiled language and its language server"
  homepage "https://github.com/jhayonline/xenith"
  license "MIT"
  url "https://github.com/jhayonline/xenith/archive/refs/tags/v0.2.0.tar.gz"
  sha256 "50d4f57548b669e7ab24a2ee6195641b20c2d1c59e5a7cfa834f7fe8c226249a"
  head "https://github.com/jhayonline/xenith.git", branch: "main"

  depends_on "rust" => :build
  # Compiled programs link against OpenSSL; macOS ships SQLite and, with the
  # Command Line Tools Homebrew already requires, the cc that links them.
  depends_on "openssl@3"

  def install
    system "cargo", "install", *std_cargo_args
    (share/"xenith/editors").install "editors/nvim"
  end

  def caveats
    <<~EOS
      Xenith links programs with the system C compiler. Check the setup with:
        xenith doctor
    EOS
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/xenith --version") unless build.head?
    system bin/"xenith", "new", "hello"
    cd "hello" do
      system bin/"xenith", "build"
      system "./target/host/debug/hello"
    end
  end
end
