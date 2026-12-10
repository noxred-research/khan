;;; khan-native-debug.el --- Explicit dape launcher for scalar-dwarf-native-v1 under GDB DAP -*- lexical-binding: t; -*-

;; Compatibility boundary: GNU Emacs 30.2 with dape 0.28.0 (GNU ELPA, GPL-3.0-or-later,
;; editors/dape-pin-v1.json) and GDB's built-in `--interpreter=dap'.  No package.el call,
;; download, build step, hook or project command runner is part of this file.
;;
;; Starting a session RUNS the native executable under GDB (ptrace): that is the consent
;; `khan-native-debug-start' represents.  GDB's DAP server can also run code on request
;; (evaluate, conditions, log points, set-variable ...); the argv below starts
;; editors/dap-guard.py in front of GDB, and the guard refuses every such request.
;;
;; Trust model: five explicit `:risky' options set in reviewed user configuration (never file
;; or directory local variables): absolute python3, absolute dap-guard.py, absolute gdb, the
;; absolute built executable and the absolute source root.  The adapter argv is one literal
;; list (no shell).  `khan-native-debug--ensure' refuses any dape config that differs from
;; what the options and the current saved buffer produce.

(require 'cl-lib)
(require 'subr-x)

(defgroup khan-native-debug nil "Debug scalar-dwarf-native-v1 executables with dape and GDB." :group 'languages)
(defmacro khan-native-debug--defoption (name doc type)
  `(defcustom ,name nil ,doc :type ',type :group 'khan-native-debug :risky t))
(khan-native-debug--defoption khan-native-debug-python "Trusted absolute python3 that runs the guard." (choice (const nil) file))
(khan-native-debug--defoption khan-native-debug-guard "Reviewed absolute path of editors/dap-guard.py." (choice (const nil) file))
(khan-native-debug--defoption khan-native-debug-gdb "Trusted absolute gdb (built-in DAP server)." (choice (const nil) file))
(khan-native-debug--defoption khan-native-debug-program "Absolute executable built with --native-debug scalar-dwarf-native-v1." (choice (const nil) file))
(khan-native-debug--defoption khan-native-debug-source-root "Absolute directory containing the .kh source; it is GDB's working directory." (choice (const nil) directory))

(defconst khan-native-debug--gdb-options
  '("--interpreter=dap" "-nx" "-nh" "-iex" "set auto-load off" "-iex" "set debuginfod enabled off"
    "-iex" "set startup-with-shell off" "-iex" "set may-call-functions off"))
(defvar dape-configs)
(defvar dape--connections)
(declare-function dape "dape")
(declare-function dape-quit "dape")

(defun khan-native-debug--plain-absolute-p (path)
  (and (stringp path) (string-prefix-p "/" path) (not (file-remote-p path))
       (not (string-match-p "[[:cntrl:]]" path)) (not (string-match-p "//" path))
       (not (string-match-p "/\\.\\.?\\(/\\|\\'\\)" path)) (not (string-suffix-p "/" path))))

(defun khan-native-debug--no-local-options ()
  (dolist (variable '(khan-native-debug-python khan-native-debug-guard khan-native-debug-gdb
                      khan-native-debug-program khan-native-debug-source-root))
    (when (local-variable-p variable)
      (user-error "Rejecting buffer-local %s: set it only in reviewed user configuration" variable))))

(defun khan-native-debug--executable (value name)
  (khan-native-debug--no-local-options)
  (unless (and (khan-native-debug--plain-absolute-p value) (file-executable-p value) (not (file-directory-p value)))
    (user-error "Set `%s' to a trusted absolute local executable" name))
  value)

(defun khan-native-debug--python () (khan-native-debug--executable khan-native-debug-python "khan-native-debug-python"))
(defun khan-native-debug--gdb () (khan-native-debug--executable khan-native-debug-gdb "khan-native-debug-gdb"))

(defun khan-native-debug--guard ()
  (khan-native-debug--no-local-options)
  (unless (and (khan-native-debug--plain-absolute-p khan-native-debug-guard)
               (file-regular-p khan-native-debug-guard) (not (file-symlink-p khan-native-debug-guard)))
    (user-error "Set `khan-native-debug-guard' to the reviewed absolute dap-guard.py path"))
  khan-native-debug-guard)

(defun khan-native-debug--program ()
  (khan-native-debug--no-local-options)
  (let ((program khan-native-debug-program))
    (unless (and (khan-native-debug--plain-absolute-p program) (file-regular-p program)
                 (file-executable-p program) (not (file-symlink-p program)))
      (user-error "`khan-native-debug-program' must be an absolute, non-symlink, executable regular file"))
    (let ((attributes (file-attributes program 'integer)))
      (unless (= (file-attribute-user-id attributes) (user-uid))
        (user-error "The program is not owned by the current user; refusing to debug it"))
      (when (/= 0 (logand (file-modes program) #o022))
        (user-error "The program is group- or world-writable; refusing to debug it")))
    program))

(defun khan-native-debug--root ()
  (khan-native-debug--no-local-options)
  (unless (and (khan-native-debug--plain-absolute-p khan-native-debug-source-root)
               (file-directory-p khan-native-debug-source-root))
    (user-error "Set `khan-native-debug-source-root' to a normalized absolute local directory"))
  khan-native-debug-source-root)

(defun khan-native-debug--command-args ()
  (append (list (khan-native-debug--guard) "--program" (khan-native-debug--program)
                "--cwd" (khan-native-debug--root) "--source" (khan-native-debug--source)
                "--" (khan-native-debug--gdb))
          khan-native-debug--gdb-options))

(defun khan-native-debug--source ()
  "Absolute saved .kh file of the current buffer, directly in the source root and not newer than the program."
  (let ((file (buffer-file-name)))
    (unless (and file (string-suffix-p ".kh" file) (khan-native-debug--plain-absolute-p file))
      (user-error "The current buffer must visit a saved .kh file by a normalized absolute path"))
    (when (buffer-modified-p)
      (user-error "The buffer has unsaved changes; the debugger maps lines of the file on disk, save first"))
    (unless (and (file-regular-p file) (not (file-symlink-p file)) (string= (file-truename file) file))
      (user-error "The source must be a readable regular non-symlink file"))
    (unless (string= (file-name-directory file) (file-name-as-directory (khan-native-debug--root)))
      (user-error "The source must be directly in `khan-native-debug-source-root'"))
    (when (time-less-p (file-attribute-modification-time (file-attributes (khan-native-debug--program)))
                       (file-attribute-modification-time (file-attributes file)))
      (user-error "The source file is newer than the executable; rebuild with --native-debug before debugging"))
    file))

(defconst khan-native-debug--config-keys
  '(modes ensure command command-args command-cwd :type :request :program :cwd))

(defun khan-native-debug--ensure (config)
  "Refuse CONFIG unless it is exactly what the explicit options produce."
  (unless (cl-loop for (key _value) on config by #'cddr always (memq key khan-native-debug--config-keys))
    (user-error "khan-native-debug refuses extra config keys; allowed: %S" khan-native-debug--config-keys))
  (cl-flet ((same (key expected)
              (unless (equal (plist-get config key) expected)
                (user-error "khan-native-debug refuses a changed %S" key))))
    (same 'command (khan-native-debug--python))
    (same 'command-args (khan-native-debug--command-args))
    (same 'command-cwd (khan-native-debug--root))
    (same :type "khan-native-gdb")
    (same :request "launch")
    (same :program (khan-native-debug--program))
    (same :cwd (khan-native-debug--root))
    (khan-native-debug--source))
  t)

(defun khan-native-debug--config ()
  (let ((config (list 'modes '(khan-mode) 'ensure #'khan-native-debug--ensure
                      'command (khan-native-debug--python)
                      'command-args (khan-native-debug--command-args)
                      'command-cwd (khan-native-debug--root)
                      :type "khan-native-gdb" :request "launch"
                      :program (khan-native-debug--program) :cwd (khan-native-debug--root))))
    (khan-native-debug--ensure config)
    config))

;;;###autoload
(defun khan-native-debug-start ()
  "Start one dape session: run the built executable under GDB for the saved .kh buffer."
  (interactive)
  (unless (locate-library "dape")
    (user-error "dape unavailable; install the reviewed pin separately (no fallback client, no package.el call)"))
  (require 'dape)
  (when (bound-and-true-p dape--connections)
    (user-error "A dape session is already active; `khan-native-debug-stop' first (one DAP owner per session)"))
  (dape (khan-native-debug--config)))

;;;###autoload
(defun khan-native-debug-stop ()
  "End the dape session and kill its buffers."
  (interactive)
  (unless (and (featurep 'dape) (bound-and-true-p dape--connections))
    (user-error "No active Khan native debug session"))
  (dape-quit))

(with-eval-after-load 'dape
  (add-to-list 'dape-configs
               `(khan-native-debug
                 modes (khan-mode)
                 ensure khan-native-debug--ensure
                 command khan-native-debug--python
                 command-args khan-native-debug--command-args
                 command-cwd khan-native-debug--root
                 :type "khan-native-gdb" :request "launch"
                 :program khan-native-debug--program :cwd khan-native-debug--root)))

(provide 'khan-native-debug)
;;; khan-native-debug.el ends here
