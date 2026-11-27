import Foundation
// Usage: swift h2t.swift <in> <out> — character-level Simplified → Traditional (ICU Hans-Hant).
let a = CommandLine.arguments
let s = try String(contentsOfFile: a[1], encoding: .utf8)
let t = s.applyingTransform(StringTransform("Hans-Hant"), reverse: false)!
try t.write(toFile: a[2], atomically: true, encoding: .utf8)
