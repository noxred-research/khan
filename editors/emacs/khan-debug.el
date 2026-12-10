;;; khan-debug.el --- Explicit dape launcher for `khan dap' -*- lexical-binding: t; -*-

;; Compatibility boundary: GNU Emacs 30.2 with dape 0.28.0 (GNU ELPA, GPL-3.0-or-later,
;; requires emacs 29.1 and jsonrpc 1.0.25; see editors/dape-pin-v1.json).
;; No package.el call, download, build step, hook or project command runner is part of this
;; file.  dape must already be installed by the user from the reviewed pin.
;;
;; Trust model: the executable, the source root and the profile are three explicit user
;; options (`:risky', so file and directory local variables cannot set them).  The adapter
;; argv is one literal list handed to dape's pipe connection (`make-process', no shell).
;; The `dape-configs' entry below is only a template for `M-x dape'; `khan-debug--ensure'
;; refuses any config whose command, argv, cwd or launch arguments differ from what the
;; explicit options and the current saved buffer produce, so a typed override, a
;; `dape-command' directory-local value or a project config cannot change what is run.

(require 'cl-lib)
(require 'subr-x)

(defgroup khan-debug nil "Debug Khan programs with dape over `khan dap'." :group 'languages)
(defcustom khan-debug-executable nil
  "Trusted absolute path of the khan executable.  Set only in reviewed user configuration."
  :type '(choice (const nil) file) :group 'khan-debug :risky t)
(defcustom khan-debug-source-root nil
  "Absolute directory below which the adapter may read the one debugged .kh file."
  :type '(choice (const nil) directory) :group 'khan-debug :risky t)
(defcustom khan-debug-profile nil
  "Explicit language profile of the debug session."
  :type '(choice (const nil) (const "legacy") (const "row-effects-experiment-0")
                 (const "annotated-generics-experiment-0"))
  :group 'khan-debug :risky t)

(defconst khan-debug--profiles '("legacy" "row-effects-experiment-0" "annotated-generics-experiment-0"))
(defvar dape-configs)
(defvar dape--connections)
(declare-function dape "dape")
(declare-function dape-quit "dape")

(defun khan-debug--plain-absolute-p (path)
  "Non-nil for a normalized absolute local PATH without control characters."
  (and (stringp path)
       (string-prefix-p "/" path)
       (not (file-remote-p path))
       (not (string-match-p "[[:cntrl:]]" path))
       (not (string-match-p "//" path))
       (not (string-match-p "/\\.\\.?\\(/\\|\\'\\)" path))
       (or (string= path "/") (not (string-suffix-p "/" path)))))

(defun khan-debug--no-local-options ()
  "Refuse file, directory or buffer-local values of the trust-bearing options."
  (dolist (variable '(khan-debug-executable khan-debug-source-root khan-debug-profile))
    (when (local-variable-p variable)
      (user-error "Rejecting buffer-local %s: set it only in reviewed user configuration" variable))))

(defun khan-debug--executable ()
  (khan-debug--no-local-options)
  (unless (and (khan-debug--plain-absolute-p khan-debug-executable)
               (file-executable-p khan-debug-executable)
               (not (file-directory-p khan-debug-executable)))
    (user-error "Set `khan-debug-executable' to a trusted absolute local executable"))
  khan-debug-executable)

(defun khan-debug--root ()
  (khan-debug--no-local-options)
  (unless (and (khan-debug--plain-absolute-p khan-debug-source-root)
               (file-directory-p khan-debug-source-root))
    (user-error "Set `khan-debug-source-root' to a normalized absolute local directory"))
  khan-debug-source-root)

(defun khan-debug--profile ()
  (khan-debug--no-local-options)
  (unless (member khan-debug-profile khan-debug--profiles)
    (user-error "Unsupported or unset `khan-debug-profile'; supported: %s"
                (string-join khan-debug--profiles ", ")))
  khan-debug-profile)

(defun khan-debug--command-args ()
  "The adapter argument vector: literal, from the explicit options only."
  (list "dap" "--stdio" "--language-profile" (khan-debug--profile)
        "--source-root" (khan-debug--root)))

(defun khan-debug--program ()
  "Absolute saved .kh file of the current buffer, strictly below the source root."
  (let ((file (buffer-file-name)))
    (unless (and file (string-suffix-p ".kh" file) (khan-debug--plain-absolute-p file))
      (user-error "The current buffer must visit a saved .kh file by a normalized absolute path"))
    (when (buffer-modified-p)
      (user-error "The buffer has unsaved changes; the adapter debugs the file on disk, save first"))
    (unless (and (file-regular-p file) (file-readable-p file) (string= (file-truename file) file))
      (user-error "The source must be a readable regular non-symlink file"))
    (unless (string-prefix-p (concat (khan-debug--root) "/") file)
      (user-error "The source file is outside `khan-debug-source-root'"))
    file))

(defconst khan-debug--config-keys
  '(modes ensure command command-args command-cwd :type :request :program)
  "The only keys a khan-debug config may carry.")

(defun khan-debug--ensure (config)
  "Refuse CONFIG unless it is exactly what the explicit options produce."
  (unless (cl-loop for (key _value) on config by #'cddr always (memq key khan-debug--config-keys))
    (user-error "khan-debug refuses extra config keys; allowed: %S" khan-debug--config-keys))
  (cl-flet ((same (key expected)
              (unless (equal (plist-get config key) expected)
                (user-error "khan-debug refuses a changed %S" key))))
    (same 'command (khan-debug--executable))
    (same 'command-args (khan-debug--command-args))
    (same 'command-cwd (khan-debug--root))
    (same :type "khan")
    (same :request "launch")
    (same :program (khan-debug--program)))
  t)

(defun khan-debug--config ()
  "Fully resolved dape config for the current buffer; signals `user-error' on refusal."
  (let ((config (list 'modes '(khan-mode)
                      'ensure #'khan-debug--ensure
                      'command (khan-debug--executable)
                      'command-args (khan-debug--command-args)
                      'command-cwd (khan-debug--root)
                      :type "khan" :request "launch" :program (khan-debug--program))))
    (khan-debug--ensure config)
    config))

;;;###autoload
(defun khan-debug-start ()
  "Start one dape session on the saved .kh file of the current buffer."
  (interactive)
  (unless (locate-library "dape")
    (user-error "dape unavailable; install the reviewed pin separately (no fallback client, no package.el call)"))
  (require 'dape)
  (when (bound-and-true-p dape--connections)
    (user-error "A dape session is already active; `khan-debug-stop' first (one DAP owner per session)"))
  (dape (khan-debug--config)))

;;;###autoload
(defun khan-debug-stop ()
  "End the dape session and kill its buffers."
  (interactive)
  (unless (and (featurep 'dape) (bound-and-true-p dape--connections))
    (user-error "No active Khan debug session"))
  (dape-quit))

(with-eval-after-load 'dape
  (add-to-list 'dape-configs
               `(khan-debug
                 modes (khan-mode)
                 ensure khan-debug--ensure
                 command khan-debug--executable
                 command-args khan-debug--command-args
                 command-cwd khan-debug--root
                 :type "khan" :request "launch" :program khan-debug--program)))

(provide 'khan-debug)
;;; khan-debug.el ends here
