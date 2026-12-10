// Native MLIR 23 bootstrap comparison consumer. This is not a Khan frontend.
// Dependencies: the private source-built MLIR 23.1.7 SDK and its LLVM 23.1.7.
// Only explicitly linked dialects, conversions, and translation interfaces are
// registered. No command-line plugin loading or external resource loader exists.

#include "mlir/Conversion/ArithToLLVM/ArithToLLVM.h"
#include "mlir/Conversion/ControlFlowToLLVM/ControlFlowToLLVM.h"
#include "mlir/Conversion/FuncToLLVM/ConvertFuncToLLVMPass.h"
#include "mlir/Conversion/MathToLLVM/MathToLLVM.h"
#include "mlir/Conversion/ReconcileUnrealizedCasts/ReconcileUnrealizedCasts.h"
#include "mlir/Dialect/Arith/IR/Arith.h"
#include "mlir/Dialect/ControlFlow/IR/ControlFlow.h"
#include "mlir/Dialect/Func/IR/FuncOps.h"
#include "mlir/Dialect/LLVMIR/LLVMDialect.h"
#include "mlir/Dialect/Math/IR/Math.h"
#include "mlir/IR/BuiltinOps.h"
#include "mlir/IR/Diagnostics.h"
#include "mlir/IR/DialectRegistry.h"
#include "mlir/IR/MLIRContext.h"
#include "mlir/Parser/Parser.h"
#include "mlir/Pass/Pass.h"
#include "mlir/Pass/PassManager.h"
#include "mlir/Pass/PassRegistry.h"
#include "mlir/Target/LLVMIR/Dialect/Builtin/BuiltinToLLVMIRTranslation.h"
#include "mlir/Target/LLVMIR/Dialect/LLVMIR/LLVMToLLVMIRTranslation.h"
#include "mlir/Target/LLVMIR/Export.h"
#include "llvm/IR/DebugInfo.h"
#include "llvm/IR/LLVMContext.h"
#include "llvm/IR/Module.h"
#include "llvm/IR/Verifier.h"
#include "llvm/Support/MemoryBuffer.h"
#include "llvm/Support/SourceMgr.h"
#include "llvm/Support/raw_ostream.h"

#include <cerrno>
#include <cstdint>
#include <cstring>
#include <fcntl.h>
#include <string>
#include <sys/stat.h>
#include <unistd.h>
#include <utility>

namespace {
constexpr std::size_t kByteLimit = 64 * 1024 * 1024;
constexpr std::size_t kDiagnosticByteLimit = 64 * 1024;
constexpr char kPipeline[] =
    "builtin.module(convert-math-to-llvm,convert-arith-to-llvm,"
    "convert-cf-to-llvm,convert-func-to-llvm,reconcile-unrealized-casts)";

void systemError(const char *stage, const char *path, int error) {
  llvm::errs() << "bootstrap-cpp: " << stage << " '" << path
               << "': " << std::strerror(error) << '\n';
}

class InputFile final {
public:
  explicit InputFile(int descriptor) : descriptor(descriptor) {}
  ~InputFile() { ::close(descriptor); }
  InputFile(const InputFile &) = delete;
  InputFile &operator=(const InputFile &) = delete;

private:
  int descriptor;
};

bool readInput(const char *path, std::string &input) {
  // O_NONBLOCK prevents a FIFO or device from blocking before the type check.
  const int fd = ::open(path, O_RDONLY | O_CLOEXEC | O_NONBLOCK);
  if (fd < 0) {
    systemError("open input", path, errno);
    return false;
  }
  InputFile file(fd);
  struct stat info {};
  if (::fstat(fd, &info) != 0) {
    systemError("stat input", path, errno);
    return false;
  }
  if (!S_ISREG(info.st_mode)) {
    llvm::errs() << "bootstrap-cpp: input must be a regular file\n";
    return false;
  }
  if (info.st_size < 0 ||
      static_cast<std::uint64_t>(info.st_size) > kByteLimit) {
    llvm::errs() << "bootstrap-cpp: MLIR input exceeds 64 MiB\n";
    return false;
  }
  input.resize(static_cast<std::size_t>(info.st_size));
  std::size_t offset = 0;
  while (offset < input.size()) {
    const ssize_t count = ::read(fd, input.data() + offset,
                                 input.size() - offset);
    if (count < 0) {
      if (errno == EINTR)
        continue;
      systemError("read input", path, errno);
      return false;
    }
    if (count == 0)
      break;
    offset += static_cast<std::size_t>(count);
  }
  input.resize(offset);
  // Never allocate beyond the checked size if another writer grows the file.
  char extra;
  ssize_t count;
  do {
    count = ::read(fd, &extra, 1);
  } while (count < 0 && errno == EINTR);
  if (count < 0) {
    systemError("read input", path, errno);
    return false;
  }
  if (count != 0) {
    llvm::errs() << "bootstrap-cpp: input grew while being read\n";
    return false;
  }
  return true;
}

class BoundedFileStream final : public llvm::raw_ostream {
public:
  explicit BoundedFileStream(int descriptor, std::size_t limit = kByteLimit)
      : descriptor(descriptor), limit(limit) {}
  ~BoundedFileStream() override { flush(); }
  int error() const { return writeError; }
  bool exceededLimit() const { return exceeded; }

private:
  void write_impl(const char *data, std::size_t size) override {
    if (writeError || exceeded)
      return;
    if (size > limit - position) {
      size = limit - position;
      exceeded = true;
    }
    while (size != 0) {
      const ssize_t count = ::write(descriptor, data, size);
      if (count < 0) {
        if (errno == EINTR)
          continue;
        writeError = errno;
        return;
      }
      if (count == 0) {
        writeError = EIO;
        return;
      }
      data += count;
      size -= static_cast<std::size_t>(count);
      position += static_cast<std::size_t>(count);
    }
  }
  std::uint64_t current_pos() const override { return position; }

  int descriptor;
  const std::size_t limit;
  std::size_t position = 0;
  int writeError = 0;
  bool exceeded = false;
};

void printDiagnostic(llvm::raw_ostream &stream, const mlir::Diagnostic &diag) {
  stream << diag.getLocation() << ": ";
  switch (diag.getSeverity()) {
  case mlir::DiagnosticSeverity::Error:
    stream << "error: ";
    break;
  case mlir::DiagnosticSeverity::Warning:
    stream << "warning: ";
    break;
  case mlir::DiagnosticSeverity::Note:
    stream << "note: ";
    break;
  case mlir::DiagnosticSeverity::Remark:
    stream << "remark: ";
    break;
  }
  diag.print(stream);
  stream << '\n';
}

bool diagnosticsFailed(BoundedFileStream &stream) {
  stream.flush();
  if (stream.error())
    systemError("write diagnostics", "<stderr>", stream.error());
  if (stream.exceededLimit())
    llvm::errs() << "\nbootstrap-cpp: native diagnostics exceed 64 KiB\n";
  return stream.error() || stream.exceededLimit();
}

void removeFailedOutput(const char *path, const struct stat &owned) {
  // Do not delete a different file if the path was replaced during emission.
  struct stat current {};
  if (::lstat(path, &current) == 0 && current.st_dev == owned.st_dev &&
      current.st_ino == owned.st_ino && ::unlink(path) != 0)
    systemError("remove failed output", path, errno);
}

bool writeOutput(const char *path, const llvm::Module &module) {
  const int fd = ::open(path, O_WRONLY | O_CREAT | O_EXCL | O_CLOEXEC, 0600);
  if (fd < 0) {
    systemError("create new output", path, errno);
    return false;
  }
  struct stat owned {};
  if (::fstat(fd, &owned) != 0) {
    systemError("stat new output", path, errno);
    ::close(fd);
    // Without inode ownership evidence, leave the path rather than unlink it.
    return false;
  }
  bool success = true;
  {
    BoundedFileStream stream(fd);
    module.print(stream, nullptr);
    stream.flush();
    if (stream.error()) {
      systemError("write output", path, stream.error());
      success = false;
    }
    if (stream.exceededLimit()) {
      llvm::errs() << "bootstrap-cpp: translated LLVM output exceeds 64 MiB\n";
      success = false;
    }
  }
  if (::close(fd) != 0) {
    systemError("close output", path, errno);
    success = false;
  }
  if (!success)
    removeFailedOutput(path, owned);
  return success;
}

void registerPasses() {
  // Register only the five factories referenced by the fixed shared pipeline.
  mlir::registerPass([] { return mlir::createConvertMathToLLVMPass(); });
  mlir::registerPass([] { return mlir::createArithToLLVMConversionPass(); });
  mlir::registerPass([] { return mlir::createConvertControlFlowToLLVMPass(); });
  mlir::registerPass([] { return mlir::createConvertFuncToLLVMPass(); });
  mlir::registerPass([] { return mlir::createReconcileUnrealizedCastsPass(); });
}
} // namespace

int main(int argc, char **argv) {
  if (argc != 3) {
    llvm::errs() << "usage: bootstrap-cpp INPUT OUTPUT\n";
    return 2;
  }
  std::string input;
  if (!readInput(argv[1], input))
    return 1;

  mlir::DialectRegistry registry;
  registry.insert<mlir::arith::ArithDialect, mlir::cf::ControlFlowDialect,
                  mlir::func::FuncDialect, mlir::math::MathDialect,
                  mlir::LLVM::LLVMDialect>();
  mlir::registerBuiltinDialectTranslation(registry);
  mlir::registerLLVMDialectTranslation(registry);
  registerPasses();

  // Context owns dialects, types and attributes. OwningOpRef owns the parsed
  // operation tree and must die before its context. Single-threaded passes also
  // keep diagnostic order stable. No unregistered dialects are enabled.
  mlir::MLIRContext context(registry, mlir::MLIRContext::Threading::DISABLED);
  // One shared budget covers MLIR diagnostics, notes, and LLVM verification.
  // Print locations directly: never open paths supplied by source attributes.
  BoundedFileStream diagnostics(STDERR_FILENO, kDiagnosticByteLimit);
  mlir::ScopedDiagnosticHandler diagnosticHandler(
      &context, [&](mlir::Diagnostic &diag) {
        printDiagnostic(diagnostics, diag);
        for (const auto &note : diag.getNotes())
          printDiagnostic(diagnostics, note);
      });
  llvm::SourceMgr sources;
  // MemoryBuffer is a non-copying view. Input and SourceMgr outlive the module.
  sources.AddNewSourceBuffer(llvm::MemoryBuffer::getMemBuffer(input, argv[1]),
                             llvm::SMLoc());
  // This handler consumes every severity; none falls back to unbounded stderr.
  auto module = mlir::parseSourceFile<mlir::ModuleOp>(
      sources, mlir::ParserConfig(&context, /*verifyAfterParse=*/true));
  if (diagnosticsFailed(diagnostics) || !module)
    return 1;

  auto pipeline = mlir::parsePassPipeline(kPipeline, diagnostics);
  if (diagnosticsFailed(diagnostics) || mlir::failed(pipeline))
    return 1;
  mlir::PassManager passes(&context, mlir::ModuleOp::getOperationName());
  static_cast<mlir::OpPassManager &>(passes) = std::move(*pipeline);
  passes.enableVerifier(true);
  const bool passesFailed = mlir::failed(passes.run(module.get()));
  if (diagnosticsFailed(diagnostics) || passesFailed)
    return 1;

  // LLVMContext owns LLVM types and constants. unique_ptr owns translated
  // LLVM Module and is destroyed first. MLIR locations survive export so
  // translation errors retain their original source locations and diagnostics.
  llvm::LLVMContext llvmContext;
  // The exporter otherwise verifies directly into unbounded llvm::errs().
  // Run that same native verifier ourselves before stripping debug metadata.
  auto llvmModule = mlir::translateModuleToLLVMIR(
      module.get(), llvmContext, "bootstrap", /*disableVerification=*/true);
  if (diagnosticsFailed(diagnostics) || !llvmModule)
    return 1;
  const bool exportInvalid = llvm::verifyModule(*llvmModule, &diagnostics);
  if (diagnosticsFailed(diagnostics) || exportInvalid)
    return 1;

  // Remove only debug/source metadata, never application strings or constants.
  // Fixed identifiers make bytes independent of absolute host input paths.
  llvm::StripDebugInfo(*llvmModule);
  llvmModule->setModuleIdentifier("bootstrap");
  llvmModule->setSourceFileName("bootstrap.mlir");
  const bool strippedInvalid = llvm::verifyModule(*llvmModule, &diagnostics);
  if (diagnosticsFailed(diagnostics) || strippedInvalid)
    return 1;
  return writeOutput(argv[2], *llvmModule) ? 0 : 1;
}
