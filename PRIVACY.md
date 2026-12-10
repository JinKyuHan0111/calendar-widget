# 개인정보처리방침 (Privacy Policy)

최종 수정일: 2026-12-10

Calendar Widget(이하 "앱")은 Windows 바탕화면에서 Google 캘린더 일정을 보고 관리하기 위한 데스크톱 앱입니다.
이 문서는 앱이 어떤 정보에 접근하고, 그 정보를 어떻게 사용하고 보관하는지 설명합니다.

## 1. 접근하는 정보

사용자가 Google 계정으로 로그인하고 권한을 허용하면, 앱은 아래 정보에 접근합니다.

| 권한 | 용도 |
| --- | --- |
| `https://www.googleapis.com/auth/calendar.readonly` | 사용자의 캘린더 목록과 이름·색상을 표시하기 위해 |
| `https://www.googleapis.com/auth/calendar.events` | 일정을 표시하고, 사용자가 요청할 때 일정을 추가·수정·삭제하기 위해 |

앱은 위 용도 외에는 정보를 사용하지 않습니다.

## 2. 정보의 저장

- 앱에는 별도의 서버가 없습니다. 모든 처리는 사용자의 PC에서만 이루어지고, Google API와 직접 통신합니다.
- 일정 데이터는 화면에 표시하기 위해 메모리에만 두며, 디스크에 저장하지 않습니다.
- 로그인 유지를 위한 리프레시 토큰은 사용자 PC의 Windows 자격 증명 관리자에 저장합니다.
- 연결된 계정의 이메일 주소와 화면 설정(표시할 캘린더, 투명도 등)은 사용자 PC의 앱 설정 폴더에 저장합니다.

## 3. 정보의 공유

앱은 사용자의 정보를 개발자를 포함한 어떤 제3자에게도 전송하거나 공유하지 않습니다.
광고, 분석, 추적 도구를 사용하지 않습니다.

## 4. Google API 서비스 사용자 데이터 정책 준수

앱이 Google API로부터 받은 정보의 사용 및 다른 앱으로의 전송은
[Google API 서비스 사용자 데이터 정책](https://developers.google.com/terms/api-services-user-data-policy)
(제한적 사용 요건 포함)을 따릅니다.

## 5. 접근 권한 철회 및 데이터 삭제

- 앱 설정에서 계정을 **제거**하면, 해당 계정의 토큰을 Google에서 폐기하고 PC에서도 삭제합니다.
- [Google 계정 → 보안 → 서드파티 앱 및 서비스](https://myaccount.google.com/connections)에서도 언제든 앱의 접근 권한을 철회할 수 있습니다.
- 앱을 삭제한 뒤 `%APPDATA%\dev.local.calendar-widget` 폴더를 지우면 PC에 남은 설정도 모두 삭제됩니다.

## 6. 문의

이 방침에 관한 문의는 OAuth 동의 화면에 표시된 개발자 지원 이메일로 연락해 주세요.

---

### English summary

Calendar Widget is a desktop app that displays and manages the user's Google Calendar events.
It requests the `calendar.readonly` and `calendar.events` scopes only to show calendars and events and to create, edit, or delete events at the user's request.
The app has no server: all data stays on the user's PC, event data is kept in memory only, and refresh tokens are stored in Windows Credential Manager.
No data is shared with the developer or any third party, and no analytics or advertising is used.
The app's use of information received from Google APIs adheres to the
[Google API Services User Data Policy](https://developers.google.com/terms/api-services-user-data-policy), including the Limited Use requirements.
Users can revoke access at any time by removing the account in the app settings or at https://myaccount.google.com/connections.
