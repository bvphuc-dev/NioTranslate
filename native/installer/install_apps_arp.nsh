; Sole Windows Settings > Installed apps entry for the current user.
; This product HKCU Software key is shared by 32-/64-bit callers on AMD64.
!define NIO_ARP_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\NioTranslate.8B8DAC42-1D91-43E5-A0B9-FB7ACA206B81"
!define NIO_ARP_OWNER "NioTranslateInstallOwner"
!define NIO_ARP_OWNER_DATA '|NioTranslate|arp-v1|${NIO_MANIFEST_SHA256}|$INSTDIR'
!define NIO_ARP_UNINSTALL '$\"$INSTDIR\Uninstall.exe$\"'
!define NIO_ARP_ICON '$\"$INSTDIR\NioTranslate.exe$\",0'

; Early read-only conflict check. $9=1 only when the key does not exist.
Function NioArpDestinationAvailable
  StrCpy $9 0
  StrCpy $0 -1
  StrCpy $3 0
  ClearErrors
  System::Call 'advapi32::RegOpenKeyExW(p -2147483647,w "${NIO_ARP_KEY}",i 0,i 1,*p .r3)i.r0'
  IfErrors arp_preflight_done
  StrCmp $0 2 arp_preflight_available
  StrCmp $0 0 0 arp_preflight_done
  StrCmp $3 0 arp_preflight_done
  System::Call 'advapi32::RegCloseKey(p r3)i'
  Goto arp_preflight_done
  arp_preflight_available:
    StrCpy $9 1
  arp_preflight_done:
FunctionEnd

!macro NioArpPut NAME DATA
  StrCpy $6 "${DATA}"
  StrLen $2 $6
  IntOp $2 $2 + 1
  IntOp $2 $2 * 2
  StrCpy $0 -1
  ClearErrors
  System::Call 'advapi32::RegSetValueExW(p r3,w "${NAME}",i 0,i 1,w r6,i r2)i.r0'
  IfErrors arp_register_close
  StrCmp $0 0 0 arp_register_close
!macroend

; Last install action, after writing the owned files, uninstaller and marker.
; RegCreateKeyExW gives an atomic new/existing disposition. Write ONLY on NEW.
; Publish DisplayName last so a failed partial registration is not listed.
Function NioRegisterOwnedArp
  StrCpy $9 0
  StrCpy $0 -1
  StrCpy $1 0
  StrCpy $3 0
  ClearErrors
  System::Call 'advapi32::RegCreateKeyExW(p -2147483647,w "${NIO_ARP_KEY}",i 0,p 0,i 0,i 3,p 0,*p .r3,*i0r1)i.r0'
  IfErrors arp_register_done
  StrCmp $0 0 0 arp_register_done
  StrCmp $3 0 arp_register_done
  StrCmp $1 1 0 arp_register_close
  !insertmacro NioArpPut "${NIO_ARP_OWNER}" "${NIO_ARP_OWNER_DATA}"
  !insertmacro NioArpPut "UninstallString" "${NIO_ARP_UNINSTALL}"
  !insertmacro NioArpPut "DisplayIcon" "${NIO_ARP_ICON}"
  !insertmacro NioArpPut "DisplayName" "NioTranslate"
  StrCpy $9 1
  arp_register_close:
    System::Call 'advapi32::RegCloseKey(p r3)i'
  arp_register_done:
FunctionEnd

; $3 open key; $5 named value; $6 expected REG_SZ. $9=1 exact, 2 missing, 0 foreign/error.
; Count includes terminator. Never accept coercion, trailing bytes, or malformed UTF-16.
Function un.NioArpMatchRaw
  StrCpy $9 0
  StrLen $8 $6
  IntOp $8 $8 + 1
  IntOp $7 $8 * 2
  ClearErrors
  System::Alloc $7
  Pop $4
  IfErrors arp_match_done
  StrCmp $4 0 arp_match_done
  StrCmp $4 "" arp_match_done
  StrCpy $0 -1
  StrCpy $1 0
  StrCpy $2 $7
  ClearErrors
  System::Call 'advapi32::RegQueryValueExW(p r3,w r5,p 0,*i .r1,p r4,*i r2 r2)i.r0'
  IfErrors arp_match_free
  StrCmp $0 2 arp_match_missing
  StrCmp $0 0 0 arp_match_free
  StrCmp $1 1 0 arp_match_free
  StrCmp $2 $7 0 arp_match_free
  StrCpy $0 0
  ClearErrors
  System::Call 'kernel32::CompareStringOrdinal(p r4,i r8,w r6,i r8,i 0)i.r0'
  IfErrors arp_match_free
  StrCmp $0 2 0 arp_match_free
  StrCpy $9 1
  Goto arp_match_free
  arp_match_missing:
    StrCpy $9 2
  arp_match_free:
    System::Free $4
  arp_match_done:
FunctionEnd

!macro NioArpCountKnown NAME DATA
  StrCpy $5 "${NAME}"
  StrCpy $6 "${DATA}"
  Call un.NioArpMatchRaw
  StrCmp $9 2 +3
  StrCmp $9 1 0 arp_remove_close_fail
  IntOp $R0 $R0 + 1
!macroend

; This LEAF may be removed only when it is still ours with no foreign data.
; Keep a partial value set if ownership is unclear; an owned marked subset can
; be removed after a failed register. Open/query and count before a nonrecursive
; delete; ordinary Win32 APIs do not promise same-user concurrent CAS.
Function un.NioRemoveOwnedArp
  StrCpy $9 0
  StrCpy $0 -1
  StrCpy $3 0
  ClearErrors
  System::Call 'advapi32::RegOpenKeyExW(p -2147483647,w "${NIO_ARP_KEY}",i 0,i 1,*p .r3)i.r0'
  IfErrors arp_remove_done
  StrCmp $0 2 arp_remove_absent
  StrCmp $0 0 0 arp_remove_done
  StrCmp $3 0 arp_remove_done
  StrCpy $5 "${NIO_ARP_OWNER}"
  StrCpy $6 "${NIO_ARP_OWNER_DATA}"
  Call un.NioArpMatchRaw
  StrCmp $9 1 0 arp_remove_close_fail
  StrCpy $R0 1
  !insertmacro NioArpCountKnown "UninstallString" "${NIO_ARP_UNINSTALL}"
  !insertmacro NioArpCountKnown "DisplayIcon" "${NIO_ARP_ICON}"
  !insertmacro NioArpCountKnown "DisplayName" "NioTranslate"
  StrCpy $0 -1
  StrCpy $7 -1
  StrCpy $8 -1
  ClearErrors
  System::Call 'advapi32::RegQueryInfoKeyW(p r3,p 0,p 0,p 0,*i .r7,p 0,p 0,*i .r8,p 0,p 0,p 0,p 0)i.r0'
  IfErrors arp_remove_close_fail
  StrCmp $0 0 0 arp_remove_close_fail
  StrCmp $7 0 0 arp_remove_close_fail
  StrCmp $8 $R0 0 arp_remove_close_fail
  StrCpy $0 -1
  ClearErrors
  System::Call 'advapi32::RegDeleteKeyW(p -2147483647,w "${NIO_ARP_KEY}")i.r0'
  IfErrors arp_remove_close_fail
  StrCmp $0 0 arp_remove_close_success
  StrCmp $0 2 arp_remove_close_success
  arp_remove_close_fail:
    StrCpy $9 0
    Goto arp_remove_close
  arp_remove_close_success:
    StrCpy $9 1
  arp_remove_close:
    System::Call 'advapi32::RegCloseKey(p r3)i'
    Goto arp_remove_done
  arp_remove_absent:
    StrCpy $9 1
  arp_remove_done:
FunctionEnd
