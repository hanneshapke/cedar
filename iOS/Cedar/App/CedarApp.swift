import SwiftUI

@main
struct CedarApp: App {
    @UIApplicationDelegateAdaptor(PushRegistrar.self) private var push
    @State private var app = AppModel()

    init() {
        // What the server answers (conversations, files) is kept in memory only, never in the
        // HTTP cache on disk, which outlasts Cedar's lock.
        URLCache.shared = URLCache(memoryCapacity: 16 * 1024 * 1024, diskCapacity: 0)
        CedarFace.styleBars()
    }

    var body: some Scene {
        WindowGroup {
            RootView()
                .environment(app)
                .task {
                    push.attach(app)
                    app.start()
                }
        }
    }
}
