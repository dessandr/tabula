package org.tabula.mobile.privileged;

// Shizuku가 shell 권한으로 띄우는 주입기 서비스 (InjectorUserService).
interface IInjectorService {
    // Shizuku가 서비스를 끝낼 때 부르는 약속된 번호 (Shizuku UserService 규칙)
    void destroy() = 16777114;

    // 주입기를 띄우고 "포트 토큰"을 돌려줌. 이미 떠 있으면 같은 값을 돌려줌.
    String start() = 1;
}
