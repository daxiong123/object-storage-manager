cask "stratum" do
  version "0.6.0"
  sha256 :no_check

  url "https://github.com/daxiong123/object-storage-manager/releases/download/v#{version}/Stratum-v#{version}-macos-arm64.zip"
  name "Stratum"
  desc "Native macOS object storage workbench for Qiniu Kodo, Aliyun OSS and Tencent COS"
  homepage "https://github.com/daxiong123/object-storage-manager"

  depends_on arch: :arm64
  depends_on macos: :sonoma

  app "Stratum.app"

  caveats <<~EOS
    This release is ad-hoc signed and not notarized by Apple. If macOS blocks
    the first launch, allow Stratum in System Settings > Privacy & Security.
  EOS
end
