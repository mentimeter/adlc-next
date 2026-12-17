# frozen_string_literal: true

require "minitest/autorun"
require "shipping"

class PassingTest < Minitest::Test
  def test_standard_shipping
    assert_equal 500, Shipping.fee(1, false)
  end
end
