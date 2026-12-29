cask "stratum" do
  version "1.1.0"
  sha256 "4275f46f1e18eff315f26695750a9d79fdcb2b1825e46f8e58aa21924104e8ee"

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
