import type { SourceWorkerOptions, SourceRequest, SourceCompilerArtifact, SourceCompileFailure, SourceCompileSuccess } from './source-worker-host.mjs';
export interface SourceCompiler {
  /** Synchronous bounded compilation. Use createSourceWorker for wall-clock termination and UI isolation. */
  compile(input: SourceRequest): SourceCompileFailure | (SourceCompileSuccess & { bytecode: Uint8Array });
  info(): SourceCompilerArtifact & { peakLinearMemoryBytes: number };
  dispose(): void;
}
/** Pins and inspects an import-free bounded-memory artifact; never exposes a raw instance, exports or memory. */
export function createSourceCompiler(options: SourceWorkerOptions['compiler']): Promise<SourceCompiler>;
