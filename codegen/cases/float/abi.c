typedef _Float16 H;
typedef __float128 Q;

extern H rust_half(H, H, H, H, H, H, H, H, H, Q, H);
extern Q rust_quad(H, H, H, H, H, H, H, H, H, Q, H);

H c_half(H a, H b, H c, H d, H e, H f, H g, H h, H i, Q j, H k) {
    return a+b+c+d+e+f+g+h+i+(H)j+k;
}
Q c_quad(H a, H b, H c, H d, H e, H f, H g, H h, H i, Q j, H k) {
    return (Q)a+b+c+d+e+f+g+h+i+j+k;
}
int check_c(void) {
    if (rust_half(1,2,3,4,5,6,7,8,9,10,11) != 66) return 1;
    if (rust_quad(1,2,3,4,5,6,7,8,9,10,11) != 66) return 2;
    return 0;
}
