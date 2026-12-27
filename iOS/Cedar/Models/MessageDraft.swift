import Foundation

/// The text of the message box.
enum MessageDraft {
    /// The draft after a message that wasn't sent: its text again, then what was typed while it was on its way.
    static func putBack(_ text: String, before typed: String) -> String {
        typed.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? text : "\(text)\n\(typed)"
    }
}
