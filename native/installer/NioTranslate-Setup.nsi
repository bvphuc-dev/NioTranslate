; Experimental source only. The reviewed include is intentionally absent.
Unicode true
Name "NioTranslate"
OutFile "NioTranslate-Setup.exe"
RequestExecutionLevel user
SetCompressor /SOLID lzma
SetOverwrite off
AllowSkipFiles off
InstallDir "$LOCALAPPDATA\NioTranslate"
; Presentation only. The app region, registry and file guards remain unchanged.
BrandingText "NioTranslate"
Icon "${__FILEDIR__}/NioTranslate-Setup.ico"
UninstallIcon "${__FILEDIR__}/NioTranslate-Setup.ico"
InstallColors /windows
ShowInstDetails hide
ShowUnInstDetails hide
CompletedText "Đã cài xong. Mở NioTranslate.exe trong thư mục vừa chọn."
Page custom NioDestinationCreate NioDestinationLeave ": Thư mục cài đặt"
Page instfiles
Page custom NioFinishCreate NioFinishLeave ": Hoàn tất"
UninstPage uninstConfirm
UninstPage instfiles
LoadLanguageFile "${NSISDIR}/Contrib/Language files/Vietnamese.nlf"

!ifndef NIO_REVIEWED_INCLUDE
  !error "No reviewed build payload. Run only the documented release gate with real QA and an approved manifest."
!endif
!include '${NIO_REVIEWED_INCLUDE}'
!ifndef NIO_MANIFEST_SHA256
  !error "Reviewed payload identity missing."
!endif

!define NIO_STARTUP_KEY "Software\Microsoft\Windows\CurrentVersion\Run"
!define NIO_STARTUP_VALUE "NioTranslate.Public"
!define NIO_MARKER ".niotranslate-install.root"
!define NIO_OWNER_LINE "NioTranslate offline install v2-utf16le ${NIO_MANIFEST_SHA256}"
; Longest payload suffix: "\" + "ocr/licenses/" + 86-character basename.
; 159 + 100 + one terminating NUL fits ordinary Win32 MAX_PATH.
!define NIO_MAX_DESTINATION_CHARS 159
!include "${__FILEDIR__}/install_apps_arp.nsh"
!include "${__FILEDIR__}/finish_launch.nsh"

; Helpers clobber $0-$4 and return 0/1 in $9. They never write/delete paths.
!macro CommonPathGuards PREFIX
Function ${PREFIX}NioSafeExistingDirectory
  StrCpy $9 0
  StrCpy $3 $0 3
  StrCpy $4 $3 2 1
  StrCmp $4 ":\" 0 bad_existing
  check_existing:
    System::Call 'kernel32::GetFileAttributesW(w r0)i.r1'
    StrCmp $1 "-1" bad_existing
    IntOp $2 $1 & 0x400
    IntCmp $2 0 +2
    Goto bad_existing
    IntOp $2 $1 & 0x10
    IntCmp $2 0 bad_existing
    StrCmp $0 $3 good_existing
    StrLen $2 $0
    search_existing_separator:
      IntOp $2 $2 - 1
      IntCmp $2 2 existing_root bad_existing 0
      StrCpy $4 $0 1 $2
      StrCmp $4 "\" 0 search_existing_separator
      StrCpy $0 $0 $2
      Goto check_existing
    existing_root:
      StrCpy $0 $3
      Goto check_existing
  good_existing:
    StrCpy $9 1
  bad_existing:
FunctionEnd
!macroend

Function un.NioSafeRegularOrAbsent
  StrCpy $9 0
  System::Call 'kernel32::GetFileAttributesW(w r0)i.r1 ?e'
  Pop $2
  StrCmp $1 "-1" missing_regular
  IntOp $3 $1 & 0x410
  IntCmp $3 0 good_regular bad_regular bad_regular
  missing_regular:
    StrCmp $2 2 good_regular
    StrCmp $2 3 good_regular bad_regular
  good_regular:
    StrCpy $9 1
  bad_regular:
FunctionEnd

!insertmacro CommonPathGuards ""
!insertmacro CommonPathGuards "un."

Function NioVerifyNewDestination
  StrCpy $9 0
  StrCpy $0 $INSTDIR
  StrCpy $3 $0 3
  StrCpy $4 $3 2 1
  StrCmp $4 ":\" 0 new_bad
  StrLen $2 $0
  IntCmp $2 3 new_bad new_bad 0
  StrCpy $2 3
  new_check_component:
    StrCpy $4 $0 1 $2
    StrCmp $4 "" new_check_missing
    StrCmp $4 ":" new_bad
    IntOp $2 $2 + 1
    Goto new_check_component
  new_check_missing:
    System::Call 'kernel32::GetFileAttributesW(w r0)i.r1 ?e'
    Pop $2
    StrCmp $1 "-1" 0 new_bad
    ; Only the selected leaf can be new. Its normal parent must already exist.
    StrCmp $2 2 0 new_bad
    StrLen $2 $0
    new_parent_separator:
      IntOp $2 $2 - 1
      IntCmp $2 2 new_parent_root new_bad 0
      StrCpy $4 $0 1 $2
      StrCmp $4 "\" 0 new_parent_separator
      StrCpy $0 $0 $2
      Goto new_check_parent
    new_parent_root:
      StrCpy $0 $3
    new_check_parent:
      Call NioSafeExistingDirectory
  new_bad:
FunctionEnd

Function NioNormalizeDestination
  StrCpy $9 0
  StrCpy $0 $INSTDIR
  StrCpy $1 $0 2 1
  StrCmp $1 ":\" 0 normal_exit
  StrLen $2 $0
  IntCmp $2 3 normal_exit normal_exit 0
  ; Preserve the directory page's optional single trailing separator.
  StrCpy $1 $0 1 -1
  StrCmp $1 "\" 0 normal_length
  StrCpy $0 $0 -1
  normal_length:
  StrLen $2 $0
  IntCmp $2 4 0 normal_exit 0
  IntCmp $2 ${NIO_MAX_DESTINATION_CHARS} 0 0 normal_exit

  ; The NSIS opcode checks file_exists(), but our selected leaf must not
  ; exist. Use the Win32 lexical API and do not mutate INSTDIR on failure.
  StrCpy $1 ""
  StrCpy $2 0
  ClearErrors
  System::Call 'kernel32::GetFullPathNameW(w r0,i ${NSIS_MAX_STRLEN},w .r1,p 0)i.r2'
  IfErrors normal_exit
  IntCmp $2 0 normal_exit normal_exit 0
  ; A failed/truncated output is not a destination. Win32 reports required
  ; size including NUL on overflow, but excludes NUL on success.
  IntCmp $2 ${NSIS_MAX_STRLEN} normal_exit 0 normal_exit
  StrLen $3 $1
  IntCmp $3 $2 0 normal_exit normal_exit
  ; Reject dot navigation or names the lexical API otherwise rewrites,
  ; rather than silently installing into a different product folder.
  StrCmp $0 $1 0 normal_exit
  StrCpy $INSTDIR $1
  StrCpy $9 1
  normal_exit:
FunctionEnd

Function .onInit
  ; The Unicode NSIS wrapper can launch on Windows x86 or under ARM64
  ; emulation, but this package supplies native AMD64 app and OCR only.
  ; IsWow64Process2 reports the native machine in the third argument,
  ; not the architecture of this process. Fail closed if unavailable.
  ; System 3.11: omit the dot after an explicit input. '*i0r0' is in/out;
  ; '*i 0 .r0' discards output. USHORTs live in zeroed 32-bit buffers.
  StrCpy $0 0
  StrCpy $2 0
  ClearErrors
  System::Call 'kernel32::IsWow64Process2(p -1,*i0r1,*i0r0)i.r2'
  IfErrors wrong_platform
  IntCmp $2 0 wrong_platform wrong_platform 0
  IntOp $0 $0 & 0xffff
  IntCmp $0 34404 platform_ok wrong_platform wrong_platform
  wrong_platform:
    SetErrorLevel 2
    MessageBox MB_ICONSTOP "Bản này chỉ cài trên Windows 10 hoặc 11 64 bit dùng bộ xử lý Intel hoặc AMD." /SD IDOK
    Abort
  platform_ok:
    SetShellVarContext current
FunctionEnd

Var NioDestinationEdit

Function NioDestinationRefresh
  ${NSD_GetText} $NioDestinationEdit $INSTDIR
  Call NioNormalizeDestination
  StrCmp $9 1 0 destination_enable
  Call NioVerifyNewDestination
  destination_enable:
    GetDlgItem $R0 $HWNDPARENT 1
    EnableWindow $R0 $9
FunctionEnd

Function NioDestinationChanged
  Pop $R0 ; nsDialogs passes the control HWND.
  Call NioDestinationRefresh
FunctionEnd

Function NioDestinationBrowse
  Pop $R0
  StrCpy $9 0
  ; The stock directory dialog calls .onVerifyInstDir on the existing
  ; parent before appending the product name. Pick an existing parent
  ; independently, without offering the Shell a New Folder button.
  StrCpy $5 0
  System::Call '*(&w64 "Chọn ổ đĩa hoặc thư mục cha.")p.r5'
  StrCmp $5 0 destination_browse_done
  StrCmp $5 "" destination_browse_done
  System::Alloc 520
  Pop $6
  StrCmp $6 0 destination_browse_free_title
  StrCmp $6 "" destination_browse_free_title
  ; BIF_RETURNONLYFSDIRS | BIF_NONEWFOLDERBUTTON, old tree: no drag/drop.
  StrCpy $7 0
  System::Call '*(p $HWNDPARENT,p 0,p r6,p r5,i 0x201,p 0,p 0,i 0)p.r7'
  StrCmp $7 0 destination_browse_free_display
  StrCmp $7 "" destination_browse_free_display
  StrCpy $8 0
  System::Call 'shell32::SHBrowseForFolderW(p r7)p.r8'
  StrCpy $9 0
  StrCmp $8 0 destination_browse_free_info
  StrCmp $8 "" destination_browse_free_info
  System::Call 'shell32::SHGetPathFromIDListW(p r8,w .r0)i.r9'
  System::Call 'ole32::CoTaskMemFree(p r8)'
  destination_browse_free_info:
    System::Free $7
  destination_browse_free_display:
    System::Free $6
  destination_browse_free_title:
    System::Free $5
  destination_browse_done:
    StrCmp $9 1 0 destination_browse_return
    StrCpy $R1 $0 2 1
    StrCmp $R1 ":\" 0 destination_browse_return
    StrCpy $R1 $0 1 -1
    StrCmp $R1 "\" 0 destination_browse_name
    StrCpy $0 $0 -1
  destination_browse_name:
    StrCpy $R1 $0 13 -13
    StrCmp $R1 "\NioTranslate" destination_browse_update
    StrCpy $0 "$0\NioTranslate"
  destination_browse_update:
    ${NSD_SetText} $NioDestinationEdit $0
    Call NioDestinationRefresh
  destination_browse_return:
FunctionEnd

Function NioDestinationCreate
  nsDialogs::Create 1018
  Pop $0
  StrCmp $0 error destination_ui_failed
  StrCmp $0 0 destination_ui_failed
  ${NSD_CreateLabel} 0 0 100% 24u "Bấm Duyệt để chọn ổ đĩa hoặc thư mục cha.$\r$\nThư mục cài NioTranslate chỉ được tạo khi bấm Cài đặt."
  Pop $0
  ${NSD_CreateLabel} 0 31u 100% 12u "Thư mục cài đặt:"
  Pop $0
  ${NSD_CreateDirRequest} 0 45u 78% 14u "$INSTDIR"
  Pop $NioDestinationEdit
  StrCmp $NioDestinationEdit error destination_ui_failed
  StrCmp $NioDestinationEdit 0 destination_ui_failed
  ${NSD_CreateButton} 80% 45u 20% 14u "&Duyệt..."
  Pop $0
  StrCmp $0 error destination_ui_failed
  StrCmp $0 0 destination_ui_failed
  ${NSD_OnClick} $0 NioDestinationBrowse
  ${NSD_OnChange} $NioDestinationEdit NioDestinationChanged
  GetDlgItem $R0 $HWNDPARENT 1
  StrCmp $R0 0 destination_ui_failed
  ${NSD_SetText} $R0 "Cài &đặt"
  Call NioDestinationRefresh
  nsDialogs::Show
  Return
  destination_ui_failed:
    SetErrorLevel 1
    Quit
FunctionEnd

Function NioDestinationLeave
  Call NioDestinationRefresh
  StrCmp $9 1 destination_leave_done
  Abort
  destination_leave_done:
FunctionEnd

!macro NioCreateSubdir REL
  StrCpy $0 "$INSTDIR\${REL}"
  System::Call 'kernel32::CreateDirectoryW(w r0,p 0)i.r1'
  StrCmp $1 0 install_failed
!macroend

!macro NioPutFile RELDIR BASENAME SOURCE
  StrCpy $0 '$INSTDIR${RELDIR}'
  Call NioSafeExistingDirectory
  StrCmp $9 1 0 install_failed
  IfFileExists '$INSTDIR${RELDIR}\${BASENAME}' install_failed 0
  ClearErrors
  SetOutPath '$INSTDIR${RELDIR}'
  IfErrors install_failed
  File '/oname=${BASENAME}' '${SOURCE}'
  IfErrors install_failed
  IfFileExists '$INSTDIR${RELDIR}\${BASENAME}' 0 install_failed
!macroend

!macro NioUnCheckRegular REL
  StrCpy $0 "$INSTDIR\${REL}"
  Call un.NioSafeRegularOrAbsent
  StrCmp $9 1 0 uninstall_unsafe
!macroend

!macro NioUnDeleteOne REL
  IfFileExists "$INSTDIR\${REL}" 0 +4
  ClearErrors
  Delete "$INSTDIR\${REL}"
  IfErrors uninstall_incomplete
!macroend

Section "NioTranslate"
  StrCpy $NioInstallReady 0
  Call NioArpDestinationAvailable
  StrCmp $9 1 0 install_existing_arp
  Call NioNormalizeDestination
  StrCmp $9 1 0 install_failed
  Call NioVerifyNewDestination
  StrCmp $9 1 0 install_failed
  StrCpy $0 $INSTDIR
  System::Call 'kernel32::CreateDirectoryW(w r0,p 0)i.r1'
  StrCmp $1 0 install_failed
  ; A destination created by a concurrent installer is never reused.
  !insertmacro NioReviewedMakeDirs
  !insertmacro NioReviewedInstallFiles
  ClearErrors
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  IfErrors install_failed
  ClearErrors
  FileOpen $6 "$INSTDIR\${NIO_MARKER}" w
  IfErrors install_failed
  ClearErrors
  FileWriteUTF16LE /BOM $6 "${NIO_OWNER_LINE}$\r$\n"
  IfErrors install_marker_failed
  ClearErrors
  FileWriteUTF16LE $6 "$INSTDIR$\r$\n"
  IfErrors install_marker_failed
  FileClose $6
  Call NioRegisterOwnedArp
  StrCmp $9 1 install_finished
  SetErrorLevel 1
  MessageBox MB_ICONSTOP "Chưa đăng ký được NioTranslate trong Ứng dụng đã cài đặt. Các tệp đã tạo được giữ nguyên; có thể chạy Uninstall.exe trong thư mục vừa chọn." /SD IDOK
  Abort

  install_existing_arp:
    SetErrorLevel 1
    MessageBox MB_ICONSTOP "Không thể tạo mục NioTranslate trong Ứng dụng đã cài đặt. Nếu đã cài NioTranslate, hãy gỡ bản đó trước. Chưa ghi tệp cài đặt." /SD IDOK
    Abort

  install_marker_failed:
    FileClose $6
  install_failed:
    ; Preserve the folder and any unexpected data after partial failure.
    SetErrorLevel 1
    MessageBox MB_ICONSTOP "Installation stopped. Choose a new writable NioTranslate folder. Existing data has not been removed." /SD IDOK
    Abort
  install_finished:
    StrCpy $NioInstallReady 1
SectionEnd

; Only called by uninstall after this install's marker, tree and deletion checks.
; $9=1 if absent/foreign/removed; $9=0 on real query/cleanup failure.
; Uses RegQueryValueExW, not ReadRegStr (which can coerce values) or RegGetValueW
; (which can repair missing terminators). The expected count includes the NUL.
Function un.NioRemoveOwnedStartup
  StrCpy $9 0
  StrCpy $6 '"$INSTDIR\NioTranslate.exe"'
  StrLen $8 $6
  ; App requires this quoted command, including its NUL, to fit 260 code units.
  IntCmp $8 259 0 0 startup_not_representable
  IntOp $8 $8 + 1
  IntOp $5 $8 * 2
  ClearErrors
  System::Alloc $5
  Pop $4
  IfErrors startup_done
  StrCmp $4 0 startup_done
  StrCmp $4 "" startup_done

  ; Query-only first. Absent or conflicting values never require write access.
  StrCpy $7 1
  startup_open:
    ; Sign-extended predefined HKEY_CURRENT_USER; this Run key has one WOW64 view.
    StrCpy $3 0
    StrCpy $0 -1
    ClearErrors
    System::Call 'advapi32::RegOpenKeyExW(p -2147483647,w "${NIO_STARTUP_KEY}",i 0,i r7,*p .r3)i.r0'
    IfErrors startup_free
    StrCmp $0 2 startup_skip_free
    StrCmp $0 0 0 startup_free
    StrCmp $3 0 startup_free

    StrCpy $0 -1
    StrCpy $1 0
    StrCpy $2 $5
    ClearErrors
    System::Call 'advapi32::RegQueryValueExW(p r3,w "${NIO_STARTUP_VALUE}",p 0,*i .r1,p r4,*i r2 r2)i.r0'
    IfErrors startup_close
    StrCmp $0 2 startup_skip_close
    StrCmp $0 234 startup_skip_close
    StrCmp $0 0 0 startup_close
    StrCmp $1 1 0 startup_skip_close
    StrCmp $2 $5 0 startup_skip_close
    StrCpy $0 0
    ClearErrors
    System::Call 'kernel32::CompareStringOrdinal(p r4,i r8,w r6,i r8,i 0)i.r0'
    IfErrors startup_close
    StrCmp $0 0 startup_close
    StrCmp $0 2 0 startup_skip_close

    ; Acquire KEY_QUERY_VALUE|KEY_SET_VALUE only after ownership is proved,
    ; then repeat the exact raw query on that handle immediately before deletion.
    StrCmp $7 3 startup_delete
    System::Call 'advapi32::RegCloseKey(p r3)i'
    StrCpy $7 3
    Goto startup_open

  startup_delete:
    ; Win32 has no atomic compare/delete with these ordinary key APIs; this
    ; does not promise to arbitrate concurrent changes by another same-user process.
    StrCpy $0 -1
    ClearErrors
    System::Call 'advapi32::RegDeleteValueW(p r3,w "${NIO_STARTUP_VALUE}")i.r0'
    IfErrors startup_close
    StrCmp $0 0 startup_skip_close
    StrCmp $0 2 startup_skip_close startup_close

  startup_skip_close:
    StrCpy $9 1
  startup_close:
    System::Call 'advapi32::RegCloseKey(p r3)i'
    Goto startup_free
  startup_skip_free:
    StrCpy $9 1
  startup_free:
    System::Free $4
    Goto startup_done
  startup_not_representable:
    StrCpy $9 1
  startup_done:
FunctionEnd

Function un.onInit
  SetShellVarContext current
FunctionEnd

Section "Uninstall"
  ; Require marker of this exact payload and refuse redirected directories.
  StrCpy $0 $INSTDIR
  StrLen $2 $0
  IntCmp $2 3 uninstall_unsafe uninstall_unsafe 0
  Call un.NioSafeExistingDirectory
  StrCmp $9 1 0 uninstall_unsafe
  !insertmacro NioUnCheckRegular "${NIO_MARKER}"
  ClearErrors
  FileOpen $6 "$INSTDIR\${NIO_MARKER}" r
  IfErrors uninstall_unsafe
  ; Identify the only marker format this fresh-folder build writes.
  ClearErrors
  FileReadWord $6 $8
  IfErrors uninstall_bad_marker_open
  StrCmp $8 "65279" 0 uninstall_bad_marker_open
  ClearErrors
  FileReadUTF16LE $6 $7
  IfErrors uninstall_bad_marker_open
  StrCmp $7 "${NIO_OWNER_LINE}$\r$\n" 0 uninstall_bad_marker_open
  ClearErrors
  FileReadUTF16LE $6 $7
  IfErrors uninstall_bad_marker_open
  FileClose $6
  StrCmp $7 "$INSTDIR$\r$\n" 0 uninstall_unsafe
  !insertmacro NioReviewedCheckUninstallTree
  !insertmacro NioUnCheckRegular "Uninstall.exe"
  !insertmacro NioReviewedCheckUninstallFiles

  ; Try the app EXE first, so a running app blocks further cleanup.
  !insertmacro NioUnDeleteOne "NioTranslate.exe"
  !insertmacro NioReviewedDeleteOtherFiles
  ClearErrors
  SetOutPath "$TEMP"
  IfErrors uninstall_incomplete
  ; Keep the marker and uninstaller available for retry if startup cleanup fails.
  Call un.NioRemoveOwnedStartup
  StrCmp $9 1 0 uninstall_startup_incomplete
  ; Remove only our Apps entry after packaged files and startup cleanup.
  ; If registration ownership is unclear, retain the tool and marker for retry.
  Call un.NioRemoveOwnedArp
  StrCmp $9 1 0 uninstall_arp_incomplete
  !insertmacro NioUnDeleteOne "Uninstall.exe"
  !insertmacro NioUnDeleteOne "${NIO_MARKER}"
  ; Only empty directories can be removed. User-added files remain.
  !insertmacro NioReviewedRemoveEmptyDirs
  RMDir "$INSTDIR"
  Goto uninstall_finished

  uninstall_bad_marker_open:
    FileClose $6
  uninstall_unsafe:
    SetErrorLevel 1
    MessageBox MB_ICONSTOP "This is not a recognized NioTranslate installation. Nothing was removed." /SD IDOK
    Abort
  uninstall_startup_incomplete:
    SetErrorLevel 1
    MessageBox MB_ICONSTOP "Removal is incomplete. Windows startup settings could not be verified or cleared. The uninstaller was kept so you can retry." /SD IDOK
    Abort
  uninstall_arp_incomplete:
    SetErrorLevel 1
    MessageBox MB_ICONSTOP "Chưa gỡ hoàn toàn: mục trong Ứng dụng đã cài đặt không xác minh được hoặc có dữ liệu khác. Không xóa mục đó; Uninstall.exe vẫn còn để thử lại." /SD IDOK
    Abort
  uninstall_incomplete:
    SetErrorLevel 1
    MessageBox MB_ICONSTOP "Removal is incomplete. Close NioTranslate and OCR, then retry. Files outside the manifest were left untouched." /SD IDOK
    Abort
  uninstall_finished:
SectionEnd

