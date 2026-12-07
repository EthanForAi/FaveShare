import Foundation

/// The one short address for putting FaveShare on another device. The page shows the download for
/// the device it is opened on (website/get/index.html). Kotlin twin: `GetApp` in :shared.
public enum GetApp {
    public static let url = URL(string: "https://faveshare.wiseengage.ai/get")!
    /// As shown on screen, to type into a browser.
    public static let address = "faveshare.wiseengage.ai/get"
}
