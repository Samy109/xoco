#include "shapes.hpp"
#include <sstream>
#include <cstdio>
struct Counter { int64_t n; ~Counter() { std::printf("[c++ closed %d]\n", (int)n); std::fflush(stdout); } };
std::unique_ptr<Counter> Counter_new(int64_t start) { if (start < 0) throw std::runtime_error("a counter starts at 0 or more"); return std::make_unique<Counter>(Counter{start}); }
int64_t Counter_add(Counter &self, int64_t by) { return self.n += by; }
std::string Counter_name(Counter &self) { return "counter " + std::to_string(self.n); }
std::unique_ptr<Counter> Counter_twin(Counter &self) { if (self.n > 100) return nullptr; return std::make_unique<Counter>(self); }
int64_t Counter_finish(std::unique_ptr<Counter> self) { return self->n; }
std::vector<Word> shapes_words(const std::string &text) { std::istringstream s(text); std::vector<Word> v; std::string w; while (s >> w) v.push_back({w, (int64_t)w.size()}); return v; }
double shapes_sum(const std::vector<double> &xs, const std::optional<double> &plus) { double s = plus.value_or(0); for (double x : xs) s += x; return s; }
std::string shapes_join(const std::vector<std::string> &xs, const std::optional<std::string> &with) { std::string b; for (size_t i = 0; i < xs.size(); i++) { if (i && with) b += *with; b += xs[i]; } return b; }
int64_t shapes_each(int64_t n, const std::function<int64_t(int64_t, const std::string &)> &run) { int64_t s = 0; for (int64_t i = 0; i < n; i++) s += run(i, "hi"); return s; }
int64_t shapes_half(int64_t n) { if (n % 2) throw std::runtime_error("that is odd"); return n / 2; }
char32_t shapes_letter(char32_t c) { return c + 1; }
std::tuple<bool, std::optional<std::string>> shapes_both(bool ok) { if (ok) return {false, "yes \xc3\xa9"}; return {true, std::nullopt}; }
void shapes_nothing() {}
std::optional<Word> shapes_find(int64_t n) { if (!n) return std::nullopt; return Word{"w", n}; }
int64_t shapes_boom() { throw std::runtime_error("boom inside"); }
