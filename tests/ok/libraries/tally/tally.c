#include "tally.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
struct Counter { int64_t n; };
Counter *Counter_new(int64_t start, xoco_out *out) { if (start < 0) { xoco_fail(out, "a counter starts at 0 or more"); return NULL; } Counter *c = malloc(sizeof *c); c->n = start; return c; }
void Counter_free(Counter *self) { printf("[c closed %d]\n", (int)self->n); fflush(stdout); free(self); }
int64_t Counter_add(Counter *self, int64_t by) { return self->n += by; }
void Counter_name(Counter *self, xoco_out *out) { char b[40]; sprintf(b, "counter %d", (int)self->n); xoco_text(out, b); }
Counter *Counter_twin(Counter *self) { if (self->n > 100) return NULL; Counter *c = malloc(sizeof *c); c->n = self->n; return c; }
int64_t Counter_finish(Counter *self) { int64_t n = self->n; Counter_free(self); return n; }
void tally_words(const char *text, xoco_out *out) { char b[100]; strncpy(b, text, 99); b[99] = 0; for (char *w = strtok(b, " "); w; w = strtok(NULL, " ")) { xoco_text(out, w); xoco_int(out, (int64_t)strlen(w)); } }
double tally_sum(const double *xs, size_t n, const double *plus) { double s = plus ? *plus : 0; for (size_t i = 0; i < n; i++) s += xs[i]; return s; }
void tally_join(const char *const *xs, size_t n, const char *with, xoco_out *out) { char b[200] = ""; for (size_t i = 0; i < n; i++) { if (i && with) strcat(b, with); strcat(b, xs[i]); } xoco_text(out, b); }
int64_t tally_each(int64_t n, int64_t (*run)(void *, int64_t, const char *), void *w) { int64_t s = 0; for (int64_t i = 0; i < n; i++) s += run(w, i, "hi"); return s; }
int64_t tally_half(int64_t n, xoco_out *out) { if (n % 2) xoco_fail(out, "that is odd"); return n / 2; }
uint32_t tally_letter(uint32_t c) { return c + 1; }
void tally_both(bool ok, xoco_out *out) { xoco_bool(out, !ok); if (ok) xoco_text(out, "yes é"); else xoco_null(out); }
void tally_nothing(void) {}
void tally_find(int64_t n, xoco_out *out) { if (n) { xoco_text(out, "w"); xoco_int(out, n); } else xoco_null(out); }
int64_t tally_boom(void) { return -1; }
