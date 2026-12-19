; Optional launch for this installer only. No shortcuts, profile writes or startup registration.
!include "nsDialogs.nsh"

Var NioInstallReady
Var NioFinishCheckbox
Var NioFinishLaunchAccepted

Function NioFinishCreate
  StrCpy $NioFinishCheckbox 0
  StrCpy $NioFinishLaunchAccepted 0
  IfSilent nio_finish_skip
  StrCmp $NioInstallReady 1 0 nio_finish_skip
  nsDialogs::Create 1018
  Pop $0
  StrCmp $0 error nio_finish_skip
  StrCmp $0 0 nio_finish_skip
  ${NSD_CreateLabel} 0 0 100% 26u "Đã cài xong NioTranslate. Bạn luôn có thể mở NioTranslate.exe trong thư mục đã chọn."
  Pop $0
  ${NSD_CreateCheckbox} 0 32u 100% 14u "Mở &NioTranslate"
  Pop $NioFinishCheckbox
  StrCmp $NioFinishCheckbox error nio_finish_skip
  StrCmp $NioFinishCheckbox 0 nio_finish_skip
  ${NSD_Check} $NioFinishCheckbox
  nsDialogs::Show
  Return
  nio_finish_skip:
    StrCpy $NioFinishCheckbox 0
    Abort
FunctionEnd

Function NioFinishLeave
  ; This page's Next/Close action, not Cancel, records the current checkbox.
  StrCpy $NioFinishLaunchAccepted 0
  IfSilent nio_finish_leave_done
  StrCmp $NioInstallReady 1 0 nio_finish_leave_done
  StrCmp $NioFinishCheckbox 0 nio_finish_leave_done
  StrCmp $NioFinishCheckbox "" nio_finish_leave_done
  ${NSD_GetState} $NioFinishCheckbox $0
  StrCmp $0 ${BST_CHECKED} 0 nio_finish_leave_done
  StrCpy $NioFinishLaunchAccepted 1
  nio_finish_leave_done:
FunctionEnd

Function .onInstSuccess
  ; NSIS invokes this only for a successful install, right before closing.
  ; The explicit page acceptance still has to be set; silent setup cannot launch.
  IfSilent nio_launch_done
  StrCmp $NioInstallReady 1 0 nio_launch_done
  StrCmp $NioFinishLaunchAccepted 1 0 nio_launch_done
  StrCpy $NioFinishLaunchAccepted 0
  StrCpy $NioInstallReady 0
  StrCpy $0 $INSTDIR
  Call NioSafeExistingDirectory
  StrCmp $9 1 0 nio_launch_failed
  StrCpy $0 -1
  ClearErrors
  System::Call 'kernel32::GetFileAttributesW(w "$INSTDIR\NioTranslate.exe")i.r0'
  IfErrors nio_launch_failed
  StrCmp $0 -1 nio_launch_failed
  IntOp $0 $0 & 0x410
  StrCmp $0 0 0 nio_launch_failed
  ; Exec consumes OUTDIR as the working directory. Setting the variable alone
  ; does not create a missing install directory or change any startup setting.
  StrCpy $OUTDIR $INSTDIR
  ClearErrors
  Exec '"$INSTDIR\NioTranslate.exe"'
  IfErrors nio_launch_failed nio_launch_done
  nio_launch_failed:
    MessageBox MB_ICONINFORMATION "NioTranslate đã được cài nhưng chưa mở được tự động. Hãy mở NioTranslate.exe trong thư mục đã chọn." /SD IDOK
  nio_launch_done:
FunctionEnd
