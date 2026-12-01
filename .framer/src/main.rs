use framer::Project;
use framer::github::Step;
use framer::toml_edit::{Array, InlineTable};
use framer_presets::{Ci, Dist, Release, ReleasePlz, Rust, RustMonorepo, Rustfmt, Tools, Workspace};
use rouge_framer::{
    Android, AndroidToolchain, AppleToolchain, GitHubReleases, Ios, Macos, PlayInternal, RougePublish, TestFlight,
};
use std::process::ExitCode;

const CARGO_NDK_VERSION: &str = "4.1.2";
const RCODESIGN_VERSION: &str = "0.29.0";

fn main() -> ExitCode {
    let mut project = Project::new();
    project.apply(
        RustMonorepo::new()
            .rust(Rust::new("1.100"))
            .tools(Tools::new().mise_toml())
            .workspace(Workspace::new().repository("https://github.com/jcarver989/foxfire"))
            .rustfmt(
                Rustfmt::new().set("max_width", 120).set("newline_style", "Unix").set("use_small_heuristics", "Max"),
            )
            .ci(Ci::new().setup(
                Step::run("sudo apt-get update && sudo apt-get install --yes libfontconfig1-dev libxkbcommon-x11-dev libwebkit2gtk-4.1-dev mesa-vulkan-drivers")
                    .name("Install system libraries"),
            ))
            .release(
                Release::new()
                    .release_plz(
                        ReleasePlz::new()
                            .publish_to_crates_io()
                            .set("release", false)
                            .set("publish", false)
                            .set("semver_check", false),
                    )
                    .dist(
                        Dist::new()
                            // A table, because a dotted key path would split the `.` in `libwebkit2gtk-4.1-dev`.
                            .set(
                                "dependencies.apt",
                                ["libfontconfig1-dev", "libxkbcommon-x11-dev", "libwebkit2gtk-4.1-dev"]
                                    .into_iter()
                                    .map(|package| (package, "*"))
                                    .collect::<InlineTable>(),
                            )
                            .set("github-custom-runners.aarch64-apple-darwin", "macos-26")
                            .set("source-tarball", false)
                            .set("create-release", false)
                            .set("local-artifacts-jobs", ["./rouge-macos-dist"].into_iter().collect::<Array>())
                            .set("post-announce-jobs", ["./keep-desktop-latest"].into_iter().collect::<Array>()),
                    ),
            ),
    );
    project.apply(
        RougePublish::new("dev.foxfire.app")
            .name("Foxfire")
            .package("foxfire-mobile")
            .icon("assets/app-icon.png")
            // Replace the placeholder with the App Store Connect Apple ID before publishing.
            .ios(Ios::new(TestFlight::new("0")).info("NSLocalNetworkUsageDescription", "Connect to your Foxfire relay on the local network."))
            .android(
                Android::new(PlayInternal)
                    .permission("android.permission.INTERNET")
                    .toolchain(AndroidToolchain::new().cargo_ndk(CARGO_NDK_VERSION)),
            )
            .macos(
                Macos::new(GitHubReleases)
                    .toolchain(AppleToolchain::new().rcodesign(RCODESIGN_VERSION))
                    .package("foxfire-desktop")
                    // The package also builds the `fake-acp-agent` test fixture.
                    .binary("foxfire-desktop")
                    .id("dev.foxfire.desktop")
                    .icon("assets/app-icon-desktop.png")
                    .minimum_os("13.0")
                    .category("public.app-category.developer-tools")
                    .release_with_dist("foxfire-desktop-v"),
            ),
    );
    rouge_framer::run(&project)
}
