import XCTest
@testable import Cedar

/// The lock: what the server says about it, and how the client reads a locked server.
final class LockTests: XCTestCase {
    func testTheConfigSaysWhetherTheServerIsLocked() throws {
        let locked = try JSONDecoder.cedar.decode(ServerConfig.self, from: Data(
            #"{"auth_required":true,"admin_enabled":false,"vault":true,"locked":true}"#.utf8))
        XCTAssertTrue(locked.vault)
        XCTAssertTrue(locked.locked)
        // A server from before the lock has neither.
        let old = try JSONDecoder.cedar.decode(ServerConfig.self, from: Data(#"{"auth_required":true,"admin_enabled":false}"#.utf8))
        XCTAssertFalse(old.vault)
        XCTAssertFalse(old.locked)
    }

    func testALockedAnswerIsTheLockAndPostsIt() {
        let body = Data(#"{"error":{"code":"locked","message":"cedar is locked"}}"#.utf8)
        let error = ChatClient.error(status: 423, body: body)
        XCTAssertTrue(error.isLocked)
        // The app's own words, not the server's.
        XCTAssertNotEqual(error.errorDescription, "cedar is locked")

        let posted = expectation(forNotification: .cedarLocked, object: nil)
        _ = ChatClient.failure(status: 423, body: body)
        wait(for: [posted], timeout: 1)

        let other = ChatClient.error(status: 404, body: Data(#"{"error":{"code":"not_found","message":"no such conversation"}}"#.utf8))
        XCTAssertFalse(other.isLocked)
    }

    func testAWrongPasswordIsToldApart() {
        let wrong = ChatClient.error(status: 403, body: Data(#"{"error":{"code":"wrong_credential","message":"wrong"}}"#.utf8))
        XCTAssertTrue(wrong.isWrongCredential)
        let forbidden = ChatClient.error(status: 403, body: Data(#"{"error":{"code":"forbidden","message":"admins only"}}"#.utf8))
        XCTAssertFalse(forbidden.isWrongCredential)
    }

    func testDecodesTheVaultAndAnEnrollment() throws {
        let vault = try JSONDecoder.cedar.decode(VaultStatus.self, from: Data("""
        {"available":true,"enabled":true,"locked":false,"changing":false,"manage":true,
         "devices":[{"id":"dev-1","name":"iPhone","created_at":"2026-12-16T10:00:00Z"}]}
        """.utf8))
        XCTAssertTrue(vault.enabled)
        XCTAssertTrue(vault.manage)
        XCTAssertEqual(vault.devices.map(\.name), ["iPhone"])
        // A locked server's short answer.
        let short = try JSONDecoder.cedar.decode(VaultStatus.self, from: Data(#"{"enabled":true,"locked":true}"#.utf8))
        XCTAssertTrue(short.locked)
        XCTAssertEqual(short.devices, [])

        let device = try JSONDecoder.cedar.decode(DeviceEnrollment.self, from: Data(#"{"device_id":"dev-1","device_secret":"s3cret"}"#.utf8))
        XCTAssertEqual(device, DeviceEnrollment(deviceId: "dev-1", deviceSecret: "s3cret"))
    }
}
