// Test support shared by every package. It depends on `effect` alone, so any
// package can use it, including the browser-bound client.
import { FileSystem, Layer, Path } from "effect"

export { it, type Body, type LayerSuite, type Tester, type TestServices } from "./it.ts"

/** A file system with no files, and paths: what an in-process HTTP server asks for and never uses here. */
export const noFiles = Layer.merge(FileSystem.layerNoop({}), Path.layer)
