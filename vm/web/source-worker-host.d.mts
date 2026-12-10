export interface SourceWorkerOptions {
  compiler: { moduleBytes: Uint8Array; moduleSha256: string; producerSha256: string };
  vm: { moduleBytes: Uint8Array; moduleSha256: string };
}
export interface SourceRequest { source: string; entry: string; profile: 'legacy-common32-source-v1' }
export interface SourceRunRequest { arguments: number[]; fuel: number; quantum: number }
export interface SourceCompilerArtifact {
  abi: 'khan-source-common32-v1'; profile: 'legacy-common32-source-v1';
  moduleSha256: string; producerSha256: string; moduleBytes: number;
  memoryMaximumBytes: number; qualification: 'pending'; fullLanguage: false;
  memoryMeasurement: 'linear-memory-high-water-not-process-heap';
}
export interface SourceIdentity {
  compilerModuleSha256: string; compilerProducerSha256: string; vmModuleSha256: string;
  sourceSha256: string; imageSha256: string; schemaSha256: string;
  profile: 'legacy-common32-source-v1'; compilerRevision: number; workerGeneration: number;
}
export interface SourceDiagnostic { code: string; message: string; span: { start: number; end: number } }
export interface SourceCompileFailure {
  abi: 'khan-source-common32-v1'; ok: false; diagnostic: SourceDiagnostic;
  artifact: SourceCompilerArtifact; revision: number; peakLinearMemoryBytes: number;
}
export interface SourceCompileSuccess {
  abi: 'khan-source-common32-v1'; ok: true; profile: 'legacy-common32-source-v1'; languageProfile: 'Legacy';
  qualification: 'pending'; fullLanguage: false; producerSha256: string; sourceSha256: string;
  entry: string; imageSha256: string; schemaSha256: string; registerTypes: number[]; inputRegisters: number[];
  imageBytes: number; artifact: SourceCompilerArtifact; revision: number; peakLinearMemoryBytes: number;
  limits: { sourceBytes: number; tokens: number; depth: number; steps: number; functions: number;
    locals: number; stackItems: number; outputBytes: number; memoryBytes: number };
  verificationLimits: { kirSteps: number; commonWork: number };
  capabilities: { network: false; hostImports: false; gpu: false; sharedMemory: false };
}
declare const continuationBrand: unique symbol;
export interface SourceContinuation { readonly [continuationBrand]: true }
export interface SourceObservation {
  status: 'Ready' | 'Complete' | 'Yielded' | 'FuelExhausted' | 'Faulted';
  outputs: number[] | null; executed: number; fuel: number; padding: number;
  memory: { read_only: number[]; lane_partitioned: number[]; atomic: number[] };
  lanes: { registers: number[]; stack: number[]; fault: number; pc: number; sp: number;
    zero: number; halted: number; fuel: number; executed: number; padding: number }[];
}
export interface SourceExecution {
  observation: SourceObservation; identity: SourceIdentity; continuation: SourceContinuation | null; runMs?: number;
}
export type SourceWorkerCompilation = (SourceCompileFailure | (SourceCompileSuccess & { identity: SourceIdentity })) & {
  compileMs: number; continuation: null;
};
export interface SourceWorker {
  ready: Promise<{ compiler: SourceCompilerArtifact & { peakLinearMemoryBytes: number }; vmModuleSha256: string;
    workerGeneration: number; initializationMs: number; continuation: null }>;
  compile(input: SourceRequest): Promise<SourceWorkerCompilation>;
  run(input: SourceRunRequest): Promise<SourceExecution>;
  resume(ticket: SourceContinuation, refill?: number): Promise<SourceExecution>;
  cancel(): void;
  dispose(): void;
}
/** Inputs are copied before any await. Reentry rejects. Cancellation, deadline and disposal terminate the whole Worker. */
export function createSourceWorker(options: SourceWorkerOptions, deadlineMs?: number): SourceWorker;
