/* E-model HIP FFI fixture. No AMD execution or code-object interpretation. */
/*
Copyright (c) 2015 - 2023 Advanced Micro Devices, Inc. All rights reserved.

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in
all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
THE SOFTWARE.
*/
#include <stdint.h>
#include <stddef.h>
#include <stdlib.h>
#include <string.h>
typedef struct { char bytes[16]; } hipUUID;
typedef unsigned hipDeviceArch_t;
typedef struct {

  char name[256];                   ///< Device name.
  hipUUID uuid;                     ///< UUID of a device
  char luid[8];                     ///< 8-byte unique identifier. Only valid on windows
  unsigned int luidDeviceNodeMask;  ///< LUID node mask
  size_t totalGlobalMem;            ///< Size of global memory region (in bytes).
  size_t sharedMemPerBlock;         ///< Size of shared memory per block (in bytes).
  int regsPerBlock;                 ///< Registers per block.
  int warpSize;                     ///< Warp size.
  size_t memPitch;                  ///< Maximum pitch in bytes allowed by memory copies
                                    ///< pitched memory
  int maxThreadsPerBlock;           ///< Max work items per work group or workgroup max size.
  int maxThreadsDim[3];             ///< Max number of threads in each dimension (XYZ) of a block.
  int maxGridSize[3];               ///< Max grid dimensions (XYZ).
  int clockRate;                    ///< Max clock frequency of the multiProcessors in khz.
  size_t totalConstMem;             ///< Size of shared constant memory region on the device
                                    ///< (in bytes).
  int major;  ///< Major compute capability version.  This indicates the core instruction set
              ///< of the GPU architecture.  For example, a value of 11 would correspond to
              ///< Navi III (RDNA3).  See the arch feature flags for portable ways to query
              ///< feature caps.
  int minor;  ///< Minor compute capability version.  This indicates a particular configuration,
              ///< feature set, or variation within the group represented by the major compute
              ///< capability version.  For example, different models within the same major version
              ///< might have varying levels of support for certain features or optimizations.
              ///< See the arch feature flags for portable ways to query feature caps.
  size_t textureAlignment;       ///< Alignment requirement for textures
  size_t texturePitchAlignment;  ///< Pitch alignment requirement for texture references bound to
  int deviceOverlap;             ///< Deprecated. Use asyncEngineCount instead
  int multiProcessorCount;       ///< Number of multi-processors. When the GPU works in Compute
                                 ///< Unit (CU) mode, this value equals the number of CUs;
                                 ///< when in Workgroup Processor (WGP) mode, this value equels
                                 ///< half of CUs, because a single WGP contains two CUs.
  int kernelExecTimeoutEnabled;  ///< Run time limit for kernels executed on the device
  int integrated;                ///< APU vs dGPU
  int canMapHostMemory;          ///< Check whether HIP can map host memory
  int computeMode;               ///< Compute mode.
  int maxTexture1D;              ///< Maximum number of elements in 1D images
  int maxTexture1DMipmap;        ///< Maximum 1D mipmap texture size
  int maxTexture1DLinear;        ///< Maximum size for 1D textures bound to linear memory
  int maxTexture2D[2];  ///< Maximum dimensions (width, height) of 2D images, in image elements
  int maxTexture2DMipmap[2];   ///< Maximum number of elements in 2D array mipmap of images
  int maxTexture2DLinear[3];   ///< Maximum 2D tex dimensions if tex are bound to pitched memory
  int maxTexture2DGather[2];   ///< Maximum 2D tex dimensions if gather has to be performed
  int maxTexture3D[3];         ///< Maximum dimensions (width, height, depth) of 3D images, in image
                               ///< elements
  int maxTexture3DAlt[3];      ///< Maximum alternate 3D texture dims
  int maxTextureCubemap;       ///< Maximum cubemap texture dims
  int maxTexture1DLayered[2];  ///< Maximum number of elements in 1D array images
  int maxTexture2DLayered[3];  ///< Maximum number of elements in 2D array images
  int maxTextureCubemapLayered[2];  ///< Maximum cubemaps layered texture dims
  int maxSurface1D;                 ///< Maximum 1D surface size
  int maxSurface2D[2];              ///< Maximum 2D surface size
  int maxSurface3D[3];              ///< Maximum 3D surface size
  int maxSurface1DLayered[2];       ///< Maximum 1D layered surface size
  int maxSurface2DLayered[3];       ///< Maximum 2D layared surface size
  int maxSurfaceCubemap;            ///< Maximum cubemap surface size
  int maxSurfaceCubemapLayered[2];  ///< Maximum cubemap layered surface size
  size_t surfaceAlignment;          ///< Alignment requirement for surface
  int concurrentKernels;            ///< Device can possibly execute multiple kernels concurrently.
  int ECCEnabled;                   ///< Device has ECC support enabled
  int pciBusID;                     ///< PCI Bus ID.
  int pciDeviceID;                  ///< PCI Device ID
  int pciDomainID;                  ///< PCI Domain ID
  int tccDriver;                    ///< 1:If device is Tesla device using TCC driver, else 0
  int asyncEngineCount;             ///< Number of async engines
  int unifiedAddressing;            ///< Does device and host share unified address space
  int memoryClockRate;              ///< Max global memory clock frequency in khz.
  int memoryBusWidth;               ///< Global memory bus width in bits.
  int l2CacheSize;                  ///< L2 cache size.
  int persistingL2CacheMaxSize;     ///< Device's max L2 persisting lines in bytes
  int maxThreadsPerMultiProcessor;  ///< Maximum resident threads per multi-processor.
  int streamPrioritiesSupported;    ///< Device supports stream priority
  int globalL1CacheSupported;       ///< Indicates globals are cached in L1
  int localL1CacheSupported;        ///< Locals are cahced in L1
  size_t sharedMemPerMultiprocessor;  ///< Amount of shared memory available per multiprocessor.
  int regsPerMultiprocessor;          ///< registers available per multiprocessor
  int managedMemory;                  ///< Device supports allocating managed memory on this system
  int isMultiGpuBoard;                ///< 1 if device is on a multi-GPU board, 0 if not.
  int multiGpuBoardGroupID;  ///< Unique identifier for a group of devices on same multiboard GPU
  int hostNativeAtomicSupported;         ///< Link between host and device supports native atomics
  int singleToDoublePrecisionPerfRatio;  ///< Deprecated. CUDA only.
  int pageableMemoryAccess;              ///< Device supports coherently accessing pageable memory
                                         ///< without calling hipHostRegister on it
  int concurrentManagedAccess;  ///< Device can coherently access managed memory concurrently with
                                ///< the CPU
  int computePreemptionSupported;         ///< Is compute preemption supported on the device
  int canUseHostPointerForRegisteredMem;  ///< Device can access host registered memory with same
                                          ///< address as the host
  int cooperativeLaunch;                  ///< HIP device supports cooperative launch
  int cooperativeMultiDeviceLaunch;       ///< HIP device supports cooperative launch on multiple
                                          ///< devices
  size_t sharedMemPerBlockOptin;  ///< Per device m ax shared mem per block usable by special opt in
  int pageableMemoryAccessUsesHostPageTables;  ///< Device accesses pageable memory via the host's
                                               ///< page tables
  int directManagedMemAccessFromHost;  ///< Host can directly access managed memory on the device
                                       ///< without migration
  int maxBlocksPerMultiProcessor;      ///< Max number of blocks on CU
  int accessPolicyMaxWindowSize;       ///< Max value of access policy window
  size_t reservedSharedMemPerBlock;    ///< Shared memory reserved by driver per block
  int hostRegisterSupported;           ///< Device supports hipHostRegister
  int sparseHipArraySupported;         ///< Indicates if device supports sparse hip arrays
  int hostRegisterReadOnlySupported;   ///< Device supports using the hipHostRegisterReadOnly flag
                                       ///< with hipHostRegistger
  int timelineSemaphoreInteropSupported;  ///< Indicates external timeline semaphore support
  int memoryPoolsSupported;    ///< Indicates if device supports hipMallocAsync and hipMemPool APIs
  int gpuDirectRDMASupported;  ///< Indicates device support of RDMA APIs
  unsigned int gpuDirectRDMAFlushWritesOptions;  ///< Bitmask to be interpreted according to
                                                 ///< hipFlushGPUDirectRDMAWritesOptions
  int gpuDirectRDMAWritesOrdering;               ///< value of hipGPUDirectRDMAWritesOrdering
  unsigned int
      memoryPoolSupportedHandleTypes;    ///< Bitmask of handle types support with mempool based IPC
  int deferredMappingHipArraySupported;  ///< Device supports deferred mapping HIP arrays and HIP
                                         ///< mipmapped arrays
  int ipcEventSupported;                 ///< Device supports IPC events
  int clusterLaunch;                     ///< Device supports cluster launch
  int unifiedFunctionPointers;           ///< Indicates device supports unified function pointers
  int reserved[63];                      ///< CUDA Reserved.

  int hipReserved[32];  ///< Reserved for adding new entries for HIP/CUDA.

  /* HIP Only struct members */
  char gcnArchName[256];                    ///< AMD GCN Arch Name. HIP Only.
  size_t maxSharedMemoryPerMultiProcessor;  ///< Maximum Shared Memory Per CU. HIP Only.
  int clockInstructionRate;  ///< Frequency in khz of the timer used by the device-side "clock*"
                             ///< instructions.  New for HIP.
  hipDeviceArch_t arch;      ///< Architectural feature flags.  New for HIP.
  unsigned int* hdpMemFlushCntl;                ///< Addres of HDP_MEM_COHERENCY_FLUSH_CNTL register
  unsigned int* hdpRegFlushCntl;                ///< Addres of HDP_REG_COHERENCY_FLUSH_CNTL register
  int cooperativeMultiDeviceUnmatchedFunc;      ///< HIP device supports cooperative launch on
                                                ///< multiple
                                                /// devices with unmatched functions
  int cooperativeMultiDeviceUnmatchedGridDim;   ///< HIP device supports cooperative launch on
                                                ///< multiple
                                                /// devices with unmatched grid dimensions
  int cooperativeMultiDeviceUnmatchedBlockDim;  ///< HIP device supports cooperative launch on
                                                ///< multiple
                                                /// devices with unmatched block dimensions
  int cooperativeMultiDeviceUnmatchedSharedMem;  ///< HIP device supports cooperative launch on
                                                 ///< multiple
                                                 /// devices with unmatched shared memories
  int isLargeBar;                                ///< 1: if it is a large PCI bar device, else 0
  int asicRevision;                              ///< Revision of the GPU in this device

} Props;

_Static_assert(sizeof(Props)==1472, "pinned HIP R0600 ABI");
_Static_assert(offsetof(Props,gcnArchName)==1160, "pinned HIP architecture offset");
typedef void* H;
static int config[128], calls[64], next_handle=1, current_device=7;
static H allocations[8192]; static int allocation_count;
/* Program-launch log: grid x/y/z, block x, bindings, scalars of each launch ordinal. */
static int launch_log[64][6];
void fixture_set(int index,int value){config[index]=value;}
int fixture_get(int index){return index==30?current_device:calls[index];}
int fixture_launch(int ordinal,int field){return launch_log[ordinal][field];}
int hipInit(unsigned flags){calls[0]++;return config[1];}
int hipRuntimeGetVersion(int*x){*x=config[27]?config[27]:70152802;return 0;}
int hipGetDeviceCount(int*x){*x=config[17]?0:1;return config[17]?100:0;}
int hipGetDevice(int*x){*x=current_device;return 0;}
int hipSetDevice(int x){calls[23]++;if(config[23]&&x==7)return config[23];current_device=x;return 0;}
int hipGetDevicePropertiesR0600(Props*x,int ordinal){memset(x,0,sizeof(*x));strcpy(x->gcnArchName,config[28]==1?"gfx900:xnack+":config[28]==2?"gfx900:xnack-":config[28]==3?"gfx1100":config[28]==4?"gfx1030:xnack-:xnack+":"gfx1030");x->maxThreadsPerBlock=x->maxThreadsDim[0]=config[24]?config[24]:1024;x->maxGridSize[0]=config[25]?config[25]:2147483647;x->maxGridSize[1]=config[33]?config[33]:65535;x->maxGridSize[2]=65535;return 0;}
int hipModuleLoadData(H*x,const void*image){calls[3]++;if(config[3])return config[3];if(memcmp(image,"\177ELF",4))return 200;*x=(H)(uintptr_t)next_handle++;return 0;}
int hipModuleGetFunction(H*x,H module,const char*name){if(config[34])return config[34];*x=(H)(uintptr_t)next_handle++;return 0;}
int hipModuleUnload(H module){calls[4]++;return config[26];}
int hipMalloc(H*x,size_t bytes){calls[5]++;if(config[4])return config[4];if(config[35]&&calls[5]==config[35])return 701;if(config[5]&&allocation_count){*x=(char*)allocations[0]+(config[5]==2?4:0);return 0;}*x=calloc(1,bytes);allocations[allocation_count++]=*x;return 0;}
int hipFree(H x){calls[6]++;if(config[13])return config[13];for(int i=0;i<allocation_count;i++)if(allocations[i]==x){free(x);allocations[i]=0;return 0;}return 1;}
int hipMemcpyHtoD(H dst,const void*src,size_t bytes){calls[7]++;if(config[6])return config[6];memcpy(dst,src,bytes);return 0;}
int hipMemcpyDtoH(void*dst,H src,size_t bytes){calls[8]++;if(config[12])return config[12];memcpy(dst,src,bytes);return 0;}
int hipStreamCreateWithFlags(H*x,unsigned flags){calls[9]++;if(config[16])return config[16];if(flags!=1)return 1;*x=(H)(uintptr_t)next_handle++;return 0;}
int hipStreamDestroy(H x){calls[10]++;return 0;}
int hipStreamSynchronize(H x){calls[29]++;return config[29];}
int hipEventCreateWithFlags(H*x,unsigned flags){calls[11]++;if(config[21])return config[21];if(flags!=2)return 1;*x=(H)(uintptr_t)next_handle++;return 0;}
int hipEventRecord(H event,H stream){calls[12]++;return config[8];}
int hipEventQuery(H event){calls[13]++;return config[9]?config[9]:config[15]?600:0;}
int hipEventSynchronize(H event){calls[14]++;return config[10];}
int hipEventDestroy(H event){calls[15]++;return config[14];}
static void min_fault(H fault,uint32_t lane){if(lane<*(uint32_t*)fault)*(uint32_t*)fault=lane;}
/* Program mode (config[31]): a job has config[36] passes; pass ordinal n takes config[40+n] bindings and config[56+n]
   scalars. 1 records the launch and faults ordinal config[32] with config[11]-1 when set;
   2 additionally runs an independent histogram model: one binding zero-fills it, two bind
   indices then counts and count with bounds faults that keep the minimum failing lane. */
static int program_launch(unsigned gx,unsigned gy,unsigned gz,unsigned bx,H stream,void**args){
 int per=config[36]?config[36]:1,n=(calls[16]-1)%per;if(n>=16||!stream)return 1;
 int bindings=config[40+n],scalars=config[56+n];
 launch_log[n][0]=gx;launch_log[n][1]=gy;launch_log[n][2]=gz;launch_log[n][3]=bx;launch_log[n][4]=bindings;launch_log[n][5]=scalars;
 uint32_t logical=*(uint32_t*)args[2*bindings+scalars];H fault=*(H*)args[2*bindings+scalars+1];
 /* The word is initialized once per job; a later pass may legitimately see a set key. */
 if((uintptr_t)fault%4||(n==0&&*(uint32_t*)fault!=UINT32_MAX))return 1;
 if(config[11]&&n==config[32])*(uint32_t*)fault=(uint32_t)(config[11]-1);
 if(config[31]==2){
  if(bindings==1){H d=*(H*)args[0];uint64_t p=*(uint64_t*)args[1];
   for(uint32_t i=0;i<logical;i++){if(i>=p)min_fault(fault,i);else ((uint32_t*)d)[i]=0;}}
  else{H idx=*(H*)args[0];uint64_t p0=*(uint64_t*)args[1];H cnt=*(H*)args[2];uint64_t p1=*(uint64_t*)args[3];
   for(uint32_t i=0;i<logical;i++){if(i>=p0){min_fault(fault,i);continue;}
    uint32_t bin=((uint32_t*)idx)[i];if(bin>=p1)min_fault(fault,i);else ((uint32_t*)cnt)[bin]++;}}
 }
 return config[7];
}
int hipModuleLaunchKernel(H function,unsigned gx,unsigned gy,unsigned gz,unsigned bx,unsigned by,unsigned bz,unsigned shared,H stream,void**args,void**extra){
 calls[16]++;if(by!=1||bz!=1||shared||extra||!stream)return 1;
 if(config[31])return program_launch(gx,gy,gz,bx,stream,args);
 if(gy!=1||gz!=1)return 1;
 /* Independent known-source increment model. Never interprets HSA bytes. */
 int bindings=config[18]?config[18]:1, mask=config[19]?config[19]:1, scalars=config[22];
 calls[18]=gx;calls[19]=bx;if(scalars)calls[21]=*(uint32_t*)args[2*bindings];
 uint32_t logical=*(uint32_t*)args[2*bindings+scalars];H fault=*(H*)args[2*bindings+scalars+1];calls[20]=logical;
 if((uintptr_t)fault%4||*(uint32_t*)fault!=UINT32_MAX)return 1;
 if(config[11])*(uint32_t*)fault=(uint32_t)(config[11]-1);
 else for(int b=0;b<bindings;b++){
  H data=*(H*)args[2*b];uint64_t physical=*(uint64_t*)args[2*b+1];
  if(physical<logical){*(uint32_t*)fault=(uint32_t)physical;break;}
  if(mask&(1<<b))for(uint32_t i=0;i<logical;i++){if(config[20])((uint32_t*)data)[i]=0x7f800000;else ((uint32_t*)data)[i]++;}
 }
 return config[7];
}
