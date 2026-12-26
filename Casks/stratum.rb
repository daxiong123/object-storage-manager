cask "stratum" do
  version "1.0.0"
  sha256 "705404652cf22d144d526420c094a14e4cb3758da6f5df9cef006aca96f774eb"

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
