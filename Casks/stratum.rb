cask "stratum" do
  version "1.2.0"
  sha256 "095d612bb1d658741e3207572623449090c229ec587ff324fa119a93f450b9ff"

  url "https://github.com/daxiong123/Stratum/releases/download/v#{version}/Stratum-v#{version}-macos-arm64.zip"
  name "Stratum"
  desc "Native macOS object storage workbench for Qiniu Kodo, Aliyun OSS and Tencent COS"
  homepage "https://github.com/daxiong123/Stratum"

  depends_on arch: :arm64
  depends_on macos: :sonoma

  app "Stratum.app"

  caveats <<~EOS
    This release is ad-hoc signed and not notarized by Apple. If macOS blocks
    the first launch, allow Stratum in System Settings > Privacy & Security.
  EOS
end
